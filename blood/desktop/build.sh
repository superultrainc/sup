#!/bin/bash
# Release build of the desktop app from a clean export of a revision, with ThinLTO and PGO:
# build.sh OUT [REV] writes OUT (what ships: no bench driver, no probe hooks) and OUT-bench.
# Training is a tour of the embedded demo data, never of bench fixtures; it opens a window
# (bench mode: shown without taking focus). Do not run this through share.sh: it calls it.
set -euo pipefail
out=${1:?output binary}
repo=$(git -C "$(dirname "$0")" rev-parse --show-toplevel)
rev=$(git -C "$repo" rev-parse --short "${2:-HEAD}")
export PATH="$HOME/.blood/bin:$PATH"
share="$repo/../bench/share.sh"
flags=(--release --opt 3 --lto thin)
# Blood builds for macOS 15 by default; bundle.sh promises 13.
export MACOSX_DEPLOYMENT_TARGET=13.0
tmp=$(mktemp -d /tmp/sup-build.XXXXXX)
trap '[ -n "${KEEP:-}" ] || rm -rf "${tmp:?}"' EXIT; [ -z "${KEEP:-}" ] || echo "tmp $tmp" >&2
# The build and the tour may never reach a real token.
mkdir -p "$tmp/gh" "$tmp/cache" "$tmp/config"
export GH_TOKEN=sup-bench-no-token GITHUB_TOKEN=sup-bench-no-token GH_CONFIG_DIR="$tmp/gh"
export XDG_CACHE_HOME="$tmp/cache" XDG_CONFIG_HOME="$tmp/config" SUP_NO_UPDATE_CHECK=1
git -C "$repo" archive "$rev" blood | tar -x -C "$tmp"
cd "$tmp/blood"
blood pkg fetch >"$tmp/fetch.log" 2>&1
desktop/wire_vendor.sh "$tmp/blood"
printf '%s\n' wait_idle "key j" "key j" "key k" "open_pr 1428" "key tab" "scroll 60 8" "key tab" "key tab" "key tab" \
    "key escape" "key space" "key j" "key space" "key /" "type fix" "key escape" "key escape" "key cmd-k" "type the" \
    "key escape" "key ?" "key escape" "open_pr 1426" "key tab" "scroll 200 6" "scroll -200 6" "key escape" quit >"$tmp/tour"
"$share" blood build supd.main -o "$tmp/train" "${flags[@]}" --pgo "generate=$tmp/raw" >"$tmp/train.log" 2>&1
# Under the build lock too, so a tour never runs beside a benchmark.
for _ in 1 2; do "$share" env SUP_BENCH="$tmp/tour" SUP_BENCH_OUT="$tmp/tour.json" "$tmp/train" --demo; done
"$(xcrun -f llvm-profdata)" merge -o "$tmp/all.profdata" "$tmp/raw"/*.profraw
release() {
    "$share" blood build supd.main -o "$1" "${flags[@]}" --pgo "use=$tmp/$2" >"$tmp/use.log" 2>&1 || { tail -20 "$tmp/use.log"; exit 1; }
}
release "$tmp/bench-app" all.profdata
# What ships: the Probe declaration stays and the driver goes.
{
    sed '/^pub const P_FRAMES/,$d' desktop/bench.blood
    grep '^pub fn run_bench' desktop/bench.blood
    printf '    1\n}\n'
} >"$tmp/stub.blood"
mv "$tmp/stub.blood" desktop/bench.blood
# The stripped source hashes differently, so it needs its own profile: the same tour as
# key replays in a real window, which the shipped binary can do. Training keeps probe.m only so
# that window does not take focus; it is C, so the Blood functions hash as they will ship.
"$share" blood build supd.main -o "$tmp/train-ship" "${flags[@]}" --pgo "generate=$tmp/raw2" >"$tmp/train.log" 2>&1
shot() { "$share" env SUP_SCREENSHOT="$tmp/shot.png" SUP_ANIMATE=1 SUP_REAL=1 "$@" "$tmp/train-ship" --demo; }
for _ in 1 2; do
    shot SUP_KEYS="j j k space j space / f i x escape escape cmd-k t h e escape ? escape"
    shot SUP_OPEN_PR=1428 SUP_KEYS="move@600,500 scroll@600,480 scroll@600,480 tab scroll@600,480 tab tab tab escape"
    shot SUP_OPEN_PR=1426 SUP_OPEN_TAB=files SUP_KEYS="move@600,500 scroll@600,1200 scroll@600,1200 scroll@600,-1200 escape"
done
"$(xcrun -f llvm-profdata)" merge -o "$tmp/ship.profdata" "$tmp/raw2"/*.profraw
# and probe.m becomes functions that do nothing.
{
    printf '#include <stdint.h>\n'
    for f in install now arm spread read mouse burst scale; do printf 'uint64_t sup_probe_%s() { return 0; }\n' "$f"; done
} >desktop/probe.m
release "$tmp/app" ship.profdata
! grep -q 'live fn(s) unprofiled across [0-9]\{2,\}' "$tmp/use.log" || grep 'pgo:' "$tmp/use.log" >&2
cp "$tmp/app" "$out"
cp "$tmp/bench-app" "$out-bench"
echo "$rev"
