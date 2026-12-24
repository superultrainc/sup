#!/usr/bin/env bash
set -euo pipefail

# Sign (Developer ID + Hardened Runtime), notarize, staple, package (.dmg + .zip),
# and optionally publish Sup.app to GitHub Releases.
#
# Usage:
#   gpui/scripts/release-macos.sh [options]
#
# Options:
#   --app <path>              Pre-built Sup.app to sign & package (skips cargo build)
#   --version <ver>           Version string (default: Info.plist CFBundleShortVersionString)
#   --tag <tag>               GitHub release tag (default: v<version>)
#   --target <branch|sha>     Git target for GitHub release (default: main)
#   --repo <owner/name>       GitHub repo (default: superultrainc/sup)
#   --identity <name>         Codesign identity (or env SIGN_IDENTITY; required)
#   --notary-profile <name>   xcrun notarytool keychain profile (or env NOTARY_PROFILE; required)
#   --out-dir <dir>           Output directory for artifacts (default: ./dist)
#   --publish                 Upload artifacts to GitHub Releases via gh
#   --prerelease              Mark a newly created GitHub release as a prerelease
#   --latest                  Undo --prerelease; the release workflow decides what is Latest

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
APP_IN=""
VERSION=""
TAG=""
TARGET="main"
REPO="superultrainc/sup"
IDENTITY="${SIGN_IDENTITY:-}"
NOTARY_PROFILE="${NOTARY_PROFILE:-}"
OUT_DIR=""
PUBLISH=0
PRERELEASE=0

while [[ $# -gt 0 ]]; do
  case "$1" in
    --app) APP_IN="$2"; shift 2 ;;
    --version) VERSION="$2"; shift 2 ;;
    --tag) TAG="$2"; shift 2 ;;
    --target) TARGET="$2"; shift 2 ;;
    --repo) REPO="$2"; shift 2 ;;
    --identity) IDENTITY="$2"; shift 2 ;;
    --notary-profile) NOTARY_PROFILE="$2"; shift 2 ;;
    --out-dir) OUT_DIR="$2"; shift 2 ;;
    --publish) PUBLISH=1; shift ;;
    --prerelease) PRERELEASE=1; shift ;;
    --latest) PRERELEASE=0; shift ;;
    -h|--help)
      sed -n '4,22p' "$0"
      exit 0
      ;;
    *) echo "Unknown arg: $1" >&2; exit 2 ;;
  esac
done

export PATH="/opt/homebrew/bin:/usr/local/bin:$HOME/.local/bin:$HOME/.cargo/bin:$PATH"

if [[ -z "$IDENTITY" ]]; then
  echo "ERROR: signing identity required. Pass --identity <Developer ID Application: ...> or set SIGN_IDENTITY." >&2
  exit 2
fi
if [[ -z "$NOTARY_PROFILE" ]]; then
  echo "ERROR: notarytool keychain profile required. Pass --notary-profile <name> or set NOTARY_PROFILE." >&2
  exit 2
fi

WORK_DIR="$(mktemp -d -t sup-macos-release.XXXXXX)"
cleanup() {
  rm -rf "$WORK_DIR"
}
trap cleanup EXIT

if [[ -z "$APP_IN" ]]; then
  if [[ ! -x "$SCRIPT_DIR/bundle-macos.sh" ]]; then
    echo "No --app provided and bundle-macos.sh not found next to this script." >&2
    exit 1
  fi
  APP_IN="$WORK_DIR/Sup-built.app"
  BUNDLE_ARGS=(--no-sign --out "$APP_IN")
  if [[ -n "$VERSION" ]]; then
    BUNDLE_ARGS+=(--version "$VERSION")
  fi
  "$SCRIPT_DIR/bundle-macos.sh" "${BUNDLE_ARGS[@]}"
fi

if [[ ! -d "$APP_IN" ]]; then
  echo "App bundle not found: $APP_IN" >&2
  exit 1
fi

if [[ -z "$VERSION" ]]; then
  VERSION="$(/usr/libexec/PlistBuddy -c "Print :CFBundleShortVersionString" "$APP_IN/Contents/Info.plist")"
fi
if [[ -z "$TAG" ]]; then
  TAG="v${VERSION}"
fi
if [[ -z "$OUT_DIR" ]]; then
  OUT_DIR="$(pwd)/dist"
fi
mkdir -p "$OUT_DIR"

ARCH="$(lipo -archs "$APP_IN/Contents/MacOS/sup-gpui" 2>/dev/null || echo arm64)"
if [[ "$ARCH" == *"arm64"* && "$ARCH" == *"x86_64"* ]]; then
  ARCH_LABEL="universal"
else
  ARCH_LABEL="$(echo "$ARCH" | tr ' ' '-')"
fi

APP_STAGE="$WORK_DIR/Sup.app"
echo "==> Staging clean Sup.app ($VERSION, $ARCH_LABEL)..."
ditto --norsrc "$APP_IN" "$APP_STAGE"
rm -f "$APP_STAGE"/Icon$'\r' "$APP_STAGE"/Contents/Icon$'\r'
/usr/libexec/PlistBuddy -c "Set :CFBundleShortVersionString $VERSION" "$APP_STAGE/Contents/Info.plist"
/usr/libexec/PlistBuddy -c "Set :CFBundleVersion $VERSION" "$APP_STAGE/Contents/Info.plist"
xattr -cr "$APP_STAGE"

# Ensure login keychain is accessible before signing/notarizing
if ! security show-keychain-info "$HOME/Library/Keychains/login.keychain-db" >/dev/null 2>&1; then
  if [[ -t 0 ]]; then
    echo "==> Unlocking login keychain..."
    security unlock-keychain "$HOME/Library/Keychains/login.keychain-db"
  else
    echo "ERROR: login.keychain-db is locked. Run 'security unlock-keychain ~/Library/Keychains/login.keychain-db' first." >&2
    exit 1
  fi
fi

submit_notary() {
  local artifact="$1"
  echo "==> Submitting $(basename "$artifact") to Apple notary service (profile: $NOTARY_PROFILE)..."
  local out
  out="$(xcrun notarytool submit "$artifact" --keychain-profile "$NOTARY_PROFILE" --wait 2>&1)"
  echo "$out"
  local status
  status="$(echo "$out" | awk -F': ' '/^[[:space:]]*status:/ {print $2; exit}' | tr -d '\r')"
  if [[ "$status" != "Accepted" ]]; then
    local id
    id="$(echo "$out" | awk -F': ' '/^[[:space:]]*id:/ {print $2; exit}' | tr -d '\r')"
    if [[ -n "$id" ]]; then
      echo "==> Fetching notary log for $id..." >&2
      xcrun notarytool log "$id" --keychain-profile "$NOTARY_PROFILE" >&2 || true
    fi
    echo "ERROR: Notarization failed for $artifact (status: ${status:-unknown})" >&2
    exit 1
  fi
}

echo "==> Signing Sup.app with: $IDENTITY"
codesign --force --deep --options runtime --timestamp --entitlements "$SCRIPT_DIR/../macos/Sup.entitlements" --sign "$IDENTITY" "$APP_STAGE"

echo "==> Verifying Sup.app signature..."
codesign --verify --deep --strict --verbose=2 "$APP_STAGE"

NOTARY_ZIP="$WORK_DIR/Sup-notarize.zip"
echo "==> Archiving Sup.app for notarization..."
ditto -c -k --sequesterRsrc --keepParent "$APP_STAGE" "$NOTARY_ZIP"

submit_notary "$NOTARY_ZIP"
rm -f "$NOTARY_ZIP"

echo "==> Stapling notarization ticket to Sup.app..."
xcrun stapler staple "$APP_STAGE"
xcrun stapler validate "$APP_STAGE"

echo "==> Checking Gatekeeper assessment on Sup.app..."
spctl -a -vv "$APP_STAGE"

ZIP_PATH="$OUT_DIR/Sup-${VERSION}-macos-${ARCH_LABEL}.zip"
DMG_PATH="$OUT_DIR/Sup-${VERSION}-macos-${ARCH_LABEL}.dmg"
CHECKSUMS_PATH="$OUT_DIR/SHA256SUMS.txt"

echo "==> Creating distributable ZIP: $ZIP_PATH"
rm -f "$ZIP_PATH"
ditto -c -k --sequesterRsrc --keepParent "$APP_STAGE" "$ZIP_PATH"

echo "==> Creating distributable DMG: $DMG_PATH"
DMG_SRC="$WORK_DIR/dmg-root"
mkdir -p "$DMG_SRC"
ditto "$APP_STAGE" "$DMG_SRC/Sup.app"
ln -s /Applications "$DMG_SRC/Applications"
rm -f "$DMG_PATH"
hdiutil create \
  -volname "Sup" \
  -srcfolder "$DMG_SRC" \
  -ov \
  -format UDZO \
  -imagekey zlib-level=9 \
  "$DMG_PATH" >/dev/null

echo "==> Signing DMG..."
codesign --force --sign "$IDENTITY" --timestamp "$DMG_PATH"

submit_notary "$DMG_PATH"

echo "==> Stapling notarization ticket to DMG..."
xcrun stapler staple "$DMG_PATH"
xcrun stapler validate "$DMG_PATH"

echo "==> Checking Gatekeeper assessment on DMG..."
spctl -a -t open --context context:primary-signature -vv "$DMG_PATH"

echo "==> Writing SHA256SUMS.txt..."
(cd "$OUT_DIR" && shasum -a 256 "$(basename "$DMG_PATH")" "$(basename "$ZIP_PATH")" > "$(basename "$CHECKSUMS_PATH")")
cat "$CHECKSUMS_PATH"

if [[ "$PUBLISH" -eq 1 ]]; then
  echo "==> Publishing GitHub Release $TAG on $REPO..."
  NOTES="$(cat <<EOF
## Sup for macOS (${VERSION})

Native Rust/GPUI macOS desktop client for reviewing GitHub pull requests.

- **Signed & notarized** with Developer ID Application and stapled for macOS Gatekeeper
- **Architecture**: Apple Silicon (\`${ARCH_LABEL}\`), macOS 13+
- **Install**: Open \`$(basename "$DMG_PATH")\` and drag **Sup** to **Applications**, or unzip \`$(basename "$ZIP_PATH")\`
EOF
)"
  if gh release view "$TAG" --repo "$REPO" >/dev/null 2>&1; then
    gh release upload "$TAG" "$DMG_PATH" "$ZIP_PATH" "$CHECKSUMS_PATH" --repo "$REPO" --clobber
  else
    # The release workflow marks it Latest once the CLI archives are attached; `sup update` polls Latest.
    RELEASE_FLAGS=(--repo "$REPO" --target "$TARGET" --title "${TAG}" --notes "$NOTES" --latest=false)
    if [[ "$PRERELEASE" -eq 1 ]]; then
      RELEASE_FLAGS+=(--prerelease)
    fi
    gh release create "$TAG" "$DMG_PATH" "$ZIP_PATH" "$CHECKSUMS_PATH" "${RELEASE_FLAGS[@]}"
  fi
  gh release view "$TAG" --repo "$REPO" --json url -q .url
fi

echo "==> Done!"
