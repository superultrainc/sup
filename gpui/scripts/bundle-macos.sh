#!/usr/bin/env bash
set -euo pipefail

# Build and assemble Sup.app for macOS.
# Usage:
#   gpui/scripts/bundle-macos.sh [--skip-build] [--out /path/to/Sup.app]

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
GPUI_DIR="$ROOT_DIR/gpui"
TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT_DIR/target}"
OUT_APP="$TARGET_DIR/release/Sup.app"
SKIP_BUILD=0

while [[ $# -gt 0 ]]; do
  case "$1" in
    --skip-build) SKIP_BUILD=1; shift ;;
    --out) OUT_APP="$2"; shift 2 ;;
    *) echo "Unknown arg: $1" >&2; exit 2 ;;
  esac
done

if [[ "$SKIP_BUILD" -eq 0 ]]; then
  (cd "$ROOT_DIR" && cargo build --release)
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
printf 'APPL????' > "$STAGE/Contents/PkgInfo"
cp "$BIN" "$STAGE/Contents/MacOS/sup-gpui"
chmod +x "$STAGE/Contents/MacOS/sup-gpui"
cp "$GPUI_DIR/assets/AppIcon.icns" "$STAGE/Contents/Resources/AppIcon.icns"

codesign --force --deep --sign - "$STAGE"

rm -rf "$OUT_APP"
mv "$STAGE" "$OUT_APP"
echo "Bundled $OUT_APP"
