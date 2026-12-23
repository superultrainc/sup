#!/bin/bash
# Proves committed HEAD builds and passes the desktop tests, from a clean export: check_head.sh [REV]
set -euo pipefail
repo=$(git -C "$(dirname "$0")" rev-parse --show-toplevel)
rev=$(git -C "$repo" rev-parse --short "${1:-HEAD}")
export PATH="$HOME/.blood/bin:$PATH"
share="$repo/../bench/share.sh"
tmp=$(mktemp -d /tmp/sup-head.XXXXXX)
trap 'rm -rf "${tmp:?}"' EXIT
git -C "$repo" archive "$rev" blood | tar -x -C "$tmp"
cd "$tmp/blood"
"$share" blood build supd.main -o "$tmp/app" >"$tmp/build.log" 2>&1 || { echo "HEAD $rev: build FAILED"; grep -A6 'error\|rejected' "$tmp/build.log" | head -30; exit 1; }
"$share" blood test desktop >"$tmp/test.log" 2>&1 || { echo "HEAD $rev: tests FAILED"; grep -v '^ok\|^passed' "$tmp/test.log" | tail -20; exit 1; }
echo "HEAD $rev: builds, $(tail -1 "$tmp/test.log")"
