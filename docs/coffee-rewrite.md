# Sup on Coffee: architecture and migration plan

Branch `exp/coffee-rewrite`. An experiment: the GPUI app in `gpui/` stays as it is and is the baseline.

## Shape

```
core/    sup-core: GitHub, cache, filter, sort, diff parsing, highlighting, images. Unchanged.
gpui/    the shipping desktop app. Unchanged.
coffee/  sup-coffee: the same app drawn with Coffee.
tui/     unchanged.
```

- Coffee is `instant-coffee`, pinned to git rev `c2c6921` (0.1.2). crates.io only has 0.1.1.
- One root view, `SupApp`, holds all state. Background work goes through `cx.spawn`; results land on the main thread.
- One key router (`keys.rs`) on the root's `on_any_key`. ⌘ shortcuts live in the menu bar.
- GPUI-free modules are included from `gpui/src` by path (markdown, url_handler, open_in, agent_links, power), so there is one copy.
- `theme.rs` is included too. It names a few GPUI types, which `coffee/src/shim.rs` supplies.

## Capability map

| Sup today | On Coffee |
|---|---|
| Window, transparent title bar | `Window::transparent_titlebar().traffic_lights(..)` |
| Window materials | `.vibrancy(..)` plus the theme's washes. Not `NSGlassEffectView` |
| PR list | `list(n).item_height(38)` |
| Preview pane, tabs, header | flexbox nodes |
| Conversation, diff (rows of any height) | one-column `masonry` with a computed aspect per row; only visible rows are built |
| Syntax colours, word diff, wrapping | our own line breaker (`richtext.rs`): one text node per styled run |
| Images | `Pixels` decoded off the main thread |
| Text entry, IME, undo | Coffee `input` and `editor` |
| Menus, shortcuts | `cx.menus`, `on_any_key` |
| `sup://` | `cx.on_open_urls` and `CFBundleURLTypes` |
| Checkout, Rex, Herdr, T3 Code | same code as today |
| Headless tests and screenshots | `run_test` and `cx.driver` |

## What Coffee lacks

| Gap | Bridge | Cost |
|---|---|---|
| A text node has one style | break lines ourselves, place each run | more nodes per line; we own wrapping |
| Lists need heights up front | compute each height from the same layout that draws it | every row is measured when the tab opens |
| Static text can't be selected | right-click to copy a line, comment or path | the GPUI app has no selection either |
| Canvas text is system font only | code uses text nodes | none so far |
| macOS 14+, Apple Silicon only | none | GPUI build supports macOS 13 |
| Young framework (0.1.x), no outside PRs | pinned rev | bugs have to be worked around here |
| Licence is source-available, not open source | app must say "Made with Coffee" publicly | README credit |

## Stages

1. Shell, theme, real PR loading, list, preview.
2. Conversation, Commits, Checks.
3. Diff: split and unified, wrap, tree, threads, replies, submit review.
4. Keys, palette, dialogs, `sup://`, sign-in, open-in.
5. Bundle, tests, measurements.

## Comparison with GPUI

`scripts/compare_desktop.py` runs both release builds on cardinal, on the same demo data and window size.
Results go in [coffee-vs-gpui.md](coffee-vs-gpui.md).
