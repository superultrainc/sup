#!/bin/bash
# Wraps a built binary as Sup.app with the sup:// scheme: bundle.sh <binary> <out-dir> [version]
# SIGN_IDENTITY picks a Developer ID; without it the bundle is signed ad hoc.
set -euo pipefail
bin=${1:?binary} out=${2:?output directory} version=${3:-1.1.0}
here=$(cd "$(dirname "$0")" && pwd)
app="$out/Sup.app"
[ ! -e "$app" ] || { echo "$app already exists" >&2; exit 1; }
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$bin" "$app/Contents/MacOS/Sup"
cp "$here/assets/AppIcon.icns" "$app/Contents/Resources/AppIcon.icns"
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleExecutable</key><string>Sup</string>
  <key>CFBundleIdentifier</key><string>com.superultra.sup</string>
  <key>CFBundleName</key><string>Sup</string>
  <key>CFBundleDisplayName</key><string>Sup</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleIconFile</key><string>AppIcon</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>LSMinimumSystemVersion</key><string>13.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>CFBundleURLTypes</key>
  <array><dict>
    <key>CFBundleURLName</key><string>com.superultra.sup</string>
    <key>CFBundleURLSchemes</key><array><string>sup</string></array>
  </dict></array>
</dict>
</plist>
PLIST
plutil -lint "$app/Contents/Info.plist"
codesign --force --sign "${SIGN_IDENTITY:--}" "$app"
codesign --verify --deep --strict "$app"
echo "$app"
