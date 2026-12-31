#!/usr/bin/env bash
# Builds "Sup Coffee.app": its own name and bundle id, so it can sit beside Sup.app.
# Usage: coffee/scripts/bundle-macos.sh [--skip-build] [--out "/path/Sup Coffee.app"]
set -euo pipefail
cd "$(dirname "$0")/../.."
TARGET="${CARGO_TARGET_DIR:-$PWD/target}"
OUT="$TARGET/release/Sup Coffee.app"
BUILD=1
while [[ $# -gt 0 ]]; do
  case "$1" in
    --skip-build) BUILD=0; shift ;;
    --out) OUT="$2"; shift 2 ;;
    *) echo "Unknown arg: $1" >&2; exit 2 ;;
  esac
done
[[ "$OUT" == *.app ]] || { echo "--out must end in .app" >&2; exit 2; }
if [[ "$BUILD" == 1 ]]; then cargo build --release --locked -p sup-coffee; fi

STAGE="$(mktemp -d)"
trap 'rm -rf "${STAGE:?}"' EXIT
APP="$STAGE/app"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources/extension/icons"
cp coffee/macos/Info.plist "$APP/Contents/Info.plist"
VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)"
for key in CFBundleShortVersionString CFBundleVersion; do
  /usr/libexec/PlistBuddy -c "Set :$key $VERSION" "$APP/Contents/Info.plist"
done
printf 'APPL????' > "$APP/Contents/PkgInfo"
cp "$TARGET/release/sup-coffee" "$APP/Contents/MacOS/sup-coffee"
cp gpui/assets/AppIcon.icns "$APP/Contents/Resources/AppIcon.icns"
cp gpui/assets/Assets.car "$APP/Contents/Resources/Assets.car"
for f in manifest.json background.js content.js lib.js redirect.html redirect.js popup.html popup.css popup.js; do
  cp "extension/$f" "$APP/Contents/Resources/extension/$f"
done
cp extension/icons/*.png "$APP/Contents/Resources/extension/icons/"
xattr -cr "$APP"
codesign --force --deep --sign - "$APP"
rm -rf "${OUT:?}"
mv "$APP" "$OUT"
echo "Bundled $OUT"
