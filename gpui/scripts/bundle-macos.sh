#!/usr/bin/env bash
set -euo pipefail

# Build and assemble Sup.app for macOS.
# Usage:
#   gpui/scripts/bundle-macos.sh [--skip-build] [--out /path/to/Sup.app] \
#     [--version 0.3.0] [--sign-identity "-"] [--no-sign]

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
GPUI_DIR="$ROOT_DIR/gpui"
TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT_DIR/target}"
OUT_APP="$TARGET_DIR/release/Sup.app"
SKIP_BUILD=0
SIGN_IDENTITY="${SIGN_IDENTITY:--}"
NO_SIGN=0
VERSION=""

while [[ $# -gt 0 ]]; do
  case "$1" in
    --skip-build) SKIP_BUILD=1; shift ;;
    --out) OUT_APP="$2"; shift 2 ;;
    --version) VERSION="$2"; shift 2 ;;
    --sign-identity) SIGN_IDENTITY="$2"; shift 2 ;;
    --no-sign) NO_SIGN=1; shift ;;
    *) echo "Unknown arg: $1" >&2; exit 2 ;;
  esac
done

if [[ "$SKIP_BUILD" -eq 0 ]]; then
  (cd "$ROOT_DIR" && cargo build --release -p sup-gpui)
fi

BIN="$TARGET_DIR/release/sup-gpui"
if [[ ! -x "$BIN" ]]; then
  echo "Expected binary not found at $BIN" >&2
  exit 1
fi

STAGE="${OUT_APP}.staging"
rm -rf "$STAGE"
mkdir -p "$STAGE/Contents/MacOS" "$STAGE/Contents/Resources"

cp "$GPUI_DIR/macos/Info.plist" "$STAGE/Contents/Info.plist"
if [[ -n "$VERSION" ]]; then
  /usr/libexec/PlistBuddy -c "Set :CFBundleShortVersionString $VERSION" "$STAGE/Contents/Info.plist"
  /usr/libexec/PlistBuddy -c "Set :CFBundleVersion $VERSION" "$STAGE/Contents/Info.plist"
fi
printf 'APPL????' > "$STAGE/Contents/PkgInfo"
cp "$BIN" "$STAGE/Contents/MacOS/sup-gpui"
chmod +x "$STAGE/Contents/MacOS/sup-gpui"

# Compile Apple Icon Composer Liquid Glass icon (Assets.car + AppIcon.icns) when actool is available
if command -v xcrun >/dev/null 2>&1 && xcrun --find actool >/dev/null 2>&1 && [[ -d "$GPUI_DIR/macos/AppIcon.icon" ]]; then
  xcrun actool "$GPUI_DIR/macos/AppIcon.icon" \
    --compile "$STAGE/Contents/Resources" \
    --output-format human-readable-text \
    --errors \
    --output-partial-info-plist "$STAGE/Contents/Resources/.actool-partial.plist" \
    --app-icon AppIcon \
    --include-all-app-icons \
    --enable-on-demand-resources NO \
    --development-region en \
    --target-device mac \
    --minimum-deployment-target 13.0 \
    --platform macosx >/dev/null
  rm -f "$STAGE/Contents/Resources/.actool-partial.plist"
else
  cp "$GPUI_DIR/assets/AppIcon.icns" "$STAGE/Contents/Resources/AppIcon.icns"
  if [[ -f "$GPUI_DIR/assets/Assets.car" ]]; then
    cp "$GPUI_DIR/assets/Assets.car" "$STAGE/Contents/Resources/Assets.car"
  fi
fi

# Bundle the browser extension so users can install it straight from Sup without cloning the repo
if [[ -d "$ROOT_DIR/extension" ]]; then
  EXT_DST="$STAGE/Contents/Resources/extension"
  mkdir -p "$EXT_DST/icons"
  for f in manifest.json background.js content.js lib.js redirect.html redirect.js popup.html popup.css popup.js; do
    if [[ -f "$ROOT_DIR/extension/$f" ]]; then
      cp "$ROOT_DIR/extension/$f" "$EXT_DST/$f"
    fi
  done
  cp "$ROOT_DIR/extension/icons/"*.png "$EXT_DST/icons/" 2>/dev/null || true
fi

xattr -cr "$STAGE"

if [[ "$NO_SIGN" -eq 0 ]]; then
  if [[ "$SIGN_IDENTITY" == "-" ]]; then
    codesign --force --deep --sign - "$STAGE"
  else
    codesign --force --deep --options runtime --timestamp --entitlements "$GPUI_DIR/macos/Sup.entitlements" --sign "$SIGN_IDENTITY" "$STAGE"
  fi
fi

rm -rf "$OUT_APP"
mv "$STAGE" "$OUT_APP"
echo "Bundled $OUT_APP"
