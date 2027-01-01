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
- GPUI-free modules are included from `gpui/src` by path (url_handler, open_in, agent_links, power), so there is one copy.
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
| PR bodies and comments | GitHub's own `bodyHTML`, laid out to github-markdown-css sizes (`html.rs`) |
| Images | `Pixels` decoded by ImageIO off the main thread; SVGs drawn by WebKit (`webkit.rs`); GIFs move (`player.rs`) |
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
| Scroll bars follow the Mac's setting, so they stay on screen with a mouse | none; the file tree has none | GPUI draws none |
| No spring or shared-element moves between the list, preview and PR | pages switch at once | GPUI animates these |
| Young framework (0.1.x), no outside PRs | pinned rev | bugs have to be worked around here |
| Licence is source-available, not open source | app must say "Made with Coffee" publicly | README credit |

## Not in the Coffee app

- The in-app updater. "Check for Updates…" opens the releases page.
- The app icon that follows the theme.
- The Liquid Glass panes (`NSGlassEffectView`) and the star animation.
- Terminal-only features, as in GPUI.

In PR bodies, compared with github.com: Mermaid diagrams and maps show their source, maths shows its TeX, and a video
opens in the browser. Colours are the Sup theme's. `SUP_BODIES=dir SUP_SHOTS=dir cargo test -p sup-coffee --test bodies`
draws each `.html` in `dir`, to hold beside a browser's.

## Run it

```bash
make coffee-dev     # sample data
make coffee-test    # unit tests, and the app driven in a hidden window
make coffee-shots   # the same, saving pictures to /tmp/sup-shots
make coffee-app     # "Sup Coffee.app", with its own bundle id
SUP_LIVE='owner/repo#1' cargo test -p sup-coffee --test live   # real GitHub, read-only
SUP_WRITES=owner/sup-write-test cargo test -p sup-coffee --test live   # merges, approves, comments there
```

"Sup Coffee.app" also claims `sup://`. With both apps installed, macOS picks which one opens a link.

Numbers against GPUI and Blood: [coffee-vs-gpui.md](coffee-vs-gpui.md).
