#!/bin/bash
# Cache compatibility both ways: baseline Rust writes and Blood reads, then the reverse.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../../../../.." && pwd)   # sup-race
work=${1:-/tmp/bloodcore/compat}
mkdir -p "$work/rust/src" "$work/blood/app"
source /tmp/sup-rust-tui/env.sh
export PATH="$HOME/.blood/bin:$PATH" CARGO_TARGET_DIR="$work/target"

cp "$here/main.rs.in" "$work/rust/src/main.rs"
cp "$root/baseline/Cargo.lock" "$work/rust/Cargo.lock"
cat > "$work/rust/Cargo.toml" <<TOML
[package]
name = "compat"
version = "0.0.0"
edition = "2024"
[dependencies]
sup-core = { path = "$root/baseline/core" }
chrono = "0.4"
serde_json = "1"
[workspace]
TOML
(cd "$work/rust" && cargo build -q --release -j 4)

rm -rf "${work:?}/blood/core"
rsync -a --exclude .blood --exclude tools --exclude '*_tests.blood' "$root/blood/blood/core/" "$work/blood/core/"
printf 'Workspace {\n    members: ["core", "app"]\n}\n' > "$work/blood/workspace.blood"
printf 'Package {\n    name: "compat"\n    entry: "compat.main"\n    deps: [Dep { name: "supcore", source: .Path { path: "../core" } }]\n}\n' > "$work/blood/app/package.blood"
cp "$here/main.blood.in" "$work/blood/app/main.blood"
(cd "$work/blood/app" && blood build -o "$work/compat-blood" >/dev/null)

fresh() { rm -rf "${work:?}/$1"; mkdir -p "$work/$1/cache" "$work/$1/config"; export XDG_CACHE_HOME="$work/$1/cache" XDG_CONFIG_HOME="$work/$1/config"; }
status=0
fresh rust-to-blood
"$work/target/release/compat" write
"$work/compat-blood" read || status=1
fresh blood-to-rust
"$work/compat-blood" write
"$work/target/release/compat" read || status=1
exit $status
