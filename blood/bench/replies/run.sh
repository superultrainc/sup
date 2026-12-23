#!/bin/bash
# Builds both harnesses in $1 (default /tmp/bloodcore/replies): compat-rust and compat-blood.
# Run them only through fuzz.py, which sets the throwaway dirs and the stand-in token.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../../../.." && pwd)   # sup-race
work=${1:-/tmp/bloodcore/replies}
mkdir -p "$work/rust/src" "$work/blood/app"
source /tmp/sup-rust-tui/env.sh
export PATH="$HOME/.blood/bin:$PATH" CARGO_TARGET_DIR="$work/target"

rm -rf "${work:?}/rust/core"
cp -R "$root/baseline/core" "$work/rust/core"
sed -i '' 's|    DEFAULT_GITHUB_API.to_string()|    std::env::var("FUZZ_API_ROOT").expect("FUZZ_API_ROOT")|' "$work/rust/core/src/github.rs"
# Without this the harness would talk to GitHub.
grep -q 'FUZZ_API_ROOT' "$work/rust/core/src/github.rs"
! grep -q '    DEFAULT_GITHUB_API.to_string()' "$work/rust/core/src/github.rs"
# The dump functions are the instrumented baseline bench-core's.
{ cat "$here/main.rs.in"; awk '/^fn q\(/{on=1} /^fn dump_diff\(/{on=0} on' "$root/bench/baseline-instrumented/bench-core/src/main.rs"; } > "$work/rust/src/main.rs"
cp "$root/baseline/Cargo.lock" "$work/rust/Cargo.lock"
cat > "$work/rust/Cargo.toml" <<TOML
[package]
name = "replies"
version = "0.0.0"
edition = "2024"
[dependencies]
sup-core = { path = "core" }
anyhow = "1"
chrono = "0.4"
serde_json = "1"
serde = { version = "1", features = ["derive"] }
[workspace]
resolver = "2"
members = ["core"]
TOML
# The core inherits its edition and dependency versions from the baseline workspace.
sed -n '/^\[workspace.package\]/,/^\[profile/p' "$root/baseline/Cargo.toml" | sed '/^\[profile/d' >> "$work/rust/Cargo.toml"
(cd "$work/rust" && cargo build -q --release -j 4)

rm -rf "${work:?}/blood/core"
rsync -a --exclude .blood --exclude tools --exclude '*_tests.blood' "$root/blood/blood/core/" "$work/blood/core/"
printf 'Workspace {\n    members: ["core", "app"]\n}\n' > "$work/blood/workspace.blood"
printf 'Package {\n    name: "harness"\n    entry: "harness.main"\n    deps: [Dep { name: "supcore", source: .Path { path: "../core" } }]\n}\n' > "$work/blood/app/package.blood"
cp "$here/main.blood.in" "$work/blood/app/main.blood"
awk '/^pub fn dump_diff\(|^priv fn spans\(/{skip=1} !skip' "$here/../dump.blood" | sed 's/^namespace benchcore/namespace harness/' > "$work/blood/app/dump.blood"
(cd "$work/blood/app" && blood build --release -o "$work/harness-blood")
cp "$work/target/release/replies" "$work/harness-rust"
