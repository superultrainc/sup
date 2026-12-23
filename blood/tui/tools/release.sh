#!/bin/bash
# Release build of the committed TUI. release.sh OUT [TARGET]
#
# x86-64 and Linux builds use the baseline CPU, as the Rust releases do; Blood would
# otherwise require AVX2 on x86-64 and armv8.2 on arm64 Linux. PGO=1 profiles a build for
# this Mac's own CPU; it is off because it moved instructions by under 1% (and with
# `--lto full` the profile changes no code at all; use OPT="--opt 3 --lto thin"). Linux targets link with the musl files and
# rust-lld of an installed Rust toolchain (`rustup target add <target>`).
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
repo=$(git -C "$here" rev-parse --show-toplevel)
out=$(cd "$(dirname "$1")" && pwd)/$(basename "$1")
host=aarch64-apple-darwin
target=${2:-$host}
export PATH="$HOME/.blood/bin:$PATH" MACOSX_DEPLOYMENT_TARGET=11.0
[ "$target" = "$host" ] || export BLOOD_CPU=generic
work=$(mktemp -d)
git -C "$repo" archive HEAD blood/core blood/tui blood/workspace.blood | tar -x -C "$work"
ws=$work/blood
sed -i '' 's/members:.*/members: ["core", "tui"]/' "$ws/workspace.blood"

case $target in
*-linux-musl)
    arch=${target%%-*}
    rust=$(rustc --print sysroot)
    lib=$rust/lib/rustlib/$target/lib
    export PATH="$rust/lib/rustlib/$host/bin/gcc-ld:$PATH"
    export BLOOD_MUSL_SYSROOT=$work/musl
    dir=$work/musl/usr/lib/$arch-linux-musl
    mkdir -p "$dir"
    cp "$lib"/self-contained/* "$dir/"
    # What clang expects of a GCC toolchain, from the same files; musl's libm.a is empty.
    cp "$dir/crtbegin.o" "$dir/crtbeginT.o"
    cp "$lib"/libcompiler_builtins-*.rlib "$dir/libgcc.a"
    cp "$dir/libunwind.a" "$dir/libgcc_eh.a"
    printf '!<arch>\n' > "$dir/libm.a"
    ;;
esac

cd "$ws"
blood pkg lock >/dev/null
flags=(--release ${OPT:---lto full} --target "$target")
if [ "$target" = "$host" ] && [ "${PGO:-0}" = 1 ]; then
    mkdir "$work/raw"
    blood build sup.tui.main -o "$work/train" "${flags[@]}" --pgo "generate=$work/raw"
    python3 -I "$repo/blood/tui/tools/pgo_train.py" "$work/train" "$work/raw"
    "$(xcrun -f llvm-profdata)" merge -o "$work/all.profdata" "$work/raw"/*.profraw
    flags+=(--pgo "use=$work/all.profdata")
fi
blood build sup.tui.main -o "$out" "${flags[@]}"
rm -rf "${work:?}"
