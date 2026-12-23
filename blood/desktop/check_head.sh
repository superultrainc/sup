#!/bin/bash
# Proves committed HEAD builds and passes the desktop tests, from a clean export: check_head.sh [REV]
set -euo pipefail
repo=$(git -C "$(dirname "$0")" rev-parse --show-toplevel)
rev=$(git -C "$repo" rev-parse --short "${1:-HEAD}")
export PATH="$HOME/.blood/bin:$PATH"
share="$repo/../bench/share.sh"
tmp=$(mktemp -d /tmp/sup-head.XXXXXX)
trap 'rm -rf "${tmp:?}"' EXIT
# No test or build step may reach a real token.
mkdir -p "$tmp/gh" "$tmp/cache" "$tmp/config"
export GH_TOKEN=sup-bench-no-token GITHUB_TOKEN=sup-bench-no-token GH_CONFIG_DIR="$tmp/gh"
export XDG_CACHE_HOME="$tmp/cache" XDG_CONFIG_HOME="$tmp/config" SUP_NO_UPDATE_CHECK=1
git -C "$repo" archive "$rev" blood | tar -x -C "$tmp"
cd "$tmp/blood"
blood pkg fetch >"$tmp/fetch.log" 2>&1 && desktop/wire_vendor.sh "$tmp/blood" || { echo "HEAD $rev: pkg fetch FAILED"; tail -5 "$tmp/fetch.log"; exit 1; }
"$share" blood build supd.main -o "$tmp/app" >"$tmp/build.log" 2>&1 || { echo "HEAD $rev: build FAILED"; grep -A6 'error\|rejected' "$tmp/build.log" | head -30; exit 1; }
"$share" blood test desktop >"$tmp/test.log" 2>&1 || { echo "HEAD $rev: tests FAILED"; grep -v '^ok\|^passed' "$tmp/test.log" | tail -20; exit 1; }
echo "HEAD $rev: builds, $(tail -1 "$tmp/test.log")"
