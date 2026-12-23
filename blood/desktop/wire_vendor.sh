#!/bin/sh
# wire_vendor.sh ROOT: point the desktop app at ROOT/vendor/ui (pkg/ui with a faster quad shader,
# see vendor/ui/SUP_CHANGES.md) in an exported tree. Done on a copy because `terminal`, which the
# TUI needs, depends on pkg's own ui.tokens, so one workspace cannot hold both.
set -eu
cd "$1"
sed -i '' 's|Dep { name: "ui\([a-z.]*\)", source: .Blood\([ ,]\)|Dep { name: "ui\1"\2|; s|, allow_callbacks: \["blood_ui_live_relayout_cb"\] }| }|' desktop/package.blood
printf 'Workspace {\n    members: ["core", "desktop", "vendor/ui", "vendor/ui/app", "vendor/ui/authority", "vendor/ui/doc", "vendor/ui/handoff", "vendor/ui/render_plan", "vendor/ui/tokens"]\n}\n' > workspace.blood
rm -f package.lock
blood pkg lock >/dev/null
