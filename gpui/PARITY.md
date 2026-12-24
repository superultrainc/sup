# sup GPUI Feature Parity Inventory

Maps every feature of the terminal app to its GPUI equivalent in `gpui/`.

Status legend: **done**, **todo**, **dropped** (with reason).

## Core & CLI

| TUI Feature | GPUI Equivalent | Status | Notes |
|---|---|---|---|
| `gh auth token` + cached `~/.cache/sup/token` | Same token reader + 401 refresh & retry (`github.rs`) | done | Stage a |
| Auto-detect GitHub orgs via GraphQL `viewer` / `SUP_ORG` | Same GraphQL viewer query + `SUP_ORG` override (`github.rs`) | done | Stage a |
| `--mine` / `-m` mode (`involves:@me is:pr is:open`) | Same CLI flag & search shard | done | Stage a |
| `--demo` mode with offline mock PRs, details, diffs, images | Embedded `gpui/testdata/demo.json` + `gpui/testdata/images/*.png` (`demo.rs`) | done | Stage a/b/c |
| Open PR from CLI arg (`42`, `owner/repo#42`, `repo 42`, URL) | Ported `openarg` parser (`openarg.rs`) + opens directly into PR view | done | Stage a/b |
| `sup --zsh-completion` / `--complete` | Ported `completions()` logic in `openarg.rs` + CLI flags | done | Stage a |
| `sup update`, daily update check, and the palette's update dialog (check, install, skip a version, restart) | Native updater with the same steps (`updater.rs`, `ui/modals.rs`) | done | Each app updates only itself |
| Browser sign-in (OAuth device flow) on first run or when the login stops working; sign out from the palette | Same flow (`github.rs`, `ui/list_view.rs`) | done | Token shared in `~/.config/sup` |
| Star sup and send feedback from the palette | Same commands, plus a Feedback button (`ui/modals.rs`) | done | |
| `SUP_SELECTION_FILE` shell auto-cd wrapper | Kept for CLI checkout invocation + desktop status pill with checked-out path (`github.rs`, `ui/mod.rs`) | done | Stage d |

## PR List (Stage a)

| TUI Feature | GPUI Equivalent | Status | Notes |
|---|---|---|---|
| Tabular PR list (`STATUS`, `REPO`, `#`, `TITLE`, `AUTHOR`, `REVIEWER`, `BRANCH`, `+/-`) | Virtualized `uniform_list` table with 34 built-in themes (21 Dark + 13 Light, default Cinder Peak), official `sup` SVG logo, top-right filter bar, borderless text controls, GPU spinning loader, and `#` directly left of `TITLE` | done | Stage a |
| Status badges (`Draft`, `Approved`, `Denied`, `Commented`, `Review`, `Open`, `Loading`, `Merging`) | Pure colored typographic status labels without brackets, dots, or pills, matching TUI semantics & rank | done | Stage a |
| Sort by any column (natural + reverse toggle, header `↓`/`↑` marker) | Clickable column headers + `SortState` (drafts-last default) + command palette sort entries | done | Stage a/d |
| Composable filtering: `/`, `#repo`, `@reviewer`, `!author`, status name, free text | Inline filter bar (`/`), AND-composed filter logic shared with the terminal app (`core/src/filter.rs`) | done | Stage a |
| Quick filter keys: `s`/`S` status cycle, `p`/`P` repo cycle, `a` my PRs, `r` my reviews, `Esc` clear | Same keybindings + clickable toolbar filter buttons & chips | done | Stage a |
| Keyboard navigation: `j`/`k`/`↓`/`↑`, `g`/`G`, `Enter`/`v`, `d` | Same keybindings with auto-scroll into view | done | Stage a |
| Mouse navigation: click to select, second/double click to open, wheel scroll, click header to sort | Native GPUI mouse handlers on rows & headers | done | Stage a |
| Split preview pane (`space`, `ctrl+d`/`ctrl+u`, click preview to open) | Split pane showing Conversation tab beside compact PR list (`pr_view.rs`) | done | Stage b |
| List animation (`visibleCount` stagger) | Dropped | dropped | GPU-rendered `uniform_list` is instant at 120fps; artificial frame stagger hurts responsiveness |
| Help overlay (`?`) | Centered modal showing keyboard shortcuts | done | Stage a |

## PR View (Stage b)

| TUI Feature | GPUI Equivalent | Status | Notes |
|---|---|---|---|
| PR header (title, #number, repo, state badge, author, branch `head → base`, `+add -del`) | Fixed header bar with state pill, branch chips, and quick actions | done | Stage b |
| Tabs: Conversation (`1`), Files changed (`2`), Commits (`3`), Checks (`4`), `Tab`/`Shift+Tab`, mouse click | Native tab bar with counts, failing-check highlight, and vermilion underline | done | Stage b |
| Conversation tab: description card, timeline (comments, reviews, commit groups, review threads with diff snippets, resolved collapsed), merge readiness box | Styled card timeline with markdown & `StyledText` inline formatting (`markdown.rs`, `pr_view.rs`) | done | Stage b |
| Right sidebar (Reviewers, Assignees, Labels with GitHub hex colors) / compact bar on narrow windows | Responsive right sidebar (`>= 1020px`) or compact top bar | done | Stage b |
| Inline images in descriptions & comments (markdown `![](...)` and `<img ...>`, private repo `bodyHTML` signed URLs, disk cache `~/.cache/sup/img`) | Native GPU `img()` rendering via BGRA `RenderImage` (`images.rs`) | done | Stage b |
| Full-size image gallery modal (`i`) | Image lightbox overlay (`i` or click image, `←`/`→`/`h`/`l` step, `Esc` close) | done | Stage b |
| Kitty graphics protocol / half-block terminal fallback (`SUP_IMAGES`) | Dropped | dropped | GPUI renders full-resolution PNG/JPEG/GIF/WebP textures natively on the GPU |
| Commits tab (grouped by day, SHA chip, author, relative time, check icon) | Native grouped commit cards | done | Stage b |
| Checks tab (failures first, summary card, workflow/job names, status labels) | Native checks summary & list | done | Stage b |
| PR view navigation: `j`/`k`, `ctrl+d`/`ctrl+u`, `space`/`ctrl+b`, `g`/`G`, `[`/`]`, `R`, `Esc`/`q` | Same keybindings + native scrollbars & wheel | done | Stage b/c |
| In-tab search (`/`, highlight matches, `Esc` clear) | Search bar in PR view tab bar with match highlighting | done | Stage b |

## Diff View (Stage c)

| TUI Feature | GPUI Equivalent | Status | Notes |
|---|---|---|---|
| Unified diff parser (status, binary, renames, blank context lines, tab expansion, word-level LCS diff) | `core/src/diffparse.rs`, with unit tests | done | Stage c |
| Syntax highlighting (Chroma) | `syntect` syntax highlighting (parallel per-file, cached per PR) with word-diff emphasis spans (`highlight.rs`) | done | Stage c |
| Side-by-side (split) and unified layouts (`s` cycles auto / split / unified) | Split and unified virtualized rows with `s` toggle, segmented switcher & auto threshold | done | Stage c |
| Fast on big diffs | Virtualized GPUI `list(ListState)` over flat `DiffRow` items + background parsing | done | Stage c |
| File tree sidebar (grouped by dir, status letter, +/- stats, thread indicator, click to jump) | Left file-tree sidebar on wide windows with active-file highlight & click-to-jump | done | Stage c |
| File collapse/expand (`x`, auto-collapse lockfiles/generated/>1500 lines) | Same auto-collapse rules + `x` key & clickable file header | done | Stage c |
| Line wrap toggle (`w`) | Same `w` toggle + toolbar button | done | Stage c |
| Inline review threads anchored to diff lines (`n`/`N` jumps between threads) | Inline review thread cards under their lines + outdated/unanchored threads | done | Stage c |

## Actions & Modals (Stage d)

| TUI Feature | GPUI Equivalent | Status | Notes |
|---|---|---|---|
| Command palette (`ctrl+k` / `cmd+k`, substring filter, sections, sort & repo jump commands) | GPUI modal command palette (`ctrl+k` and `cmd+k`) in `ui/modals.rs` | done | Stage d |
| Checkout PR (palette-only, find local clone via `SUP_DEV_DIR`/default dirs, worktree detection, `gh pr checkout`) | Async checkout command with status pill & `SUP_SELECTION_FILE` support (`github.rs`, `ui/mod.rs`) | done | Stage d |
| Merge PR modal (`m`: allowed methods respecting repo + branch protection/rulesets, delete branch `b`, auto-merge `a`, admin bypass `!`, REST merge + `merge-async` polling + `gh pr merge` merge-queue fallback) | Full GPUI merge modal with keyboard & click controls + background merge tracking (`ui/modals.rs`, `github.rs`) | done | Stage d |
| Open in browser (`o` current PR, `O` all filtered PRs) & Copy link (`c`) | Native `open -g` + GPUI clipboard (`cx.write_to_clipboard`) | done | Stage a/b |
| — | Open in Rex, Herdr or T3 Code (`e`, PR header icon, palette) with the PR link typed in but not sent; Rex and Herdr run Claude Code in a worktree of its own (`open_in.rs`, `github.rs`) | done | Desktop only; shows the installed apps |
| Review actions: Approve (`A` + confirm), Request changes (`D` modal), Comment (`M` modal) with `@` mention completion & draft persistence | GPUI confirm modal + multiline comment editor modal with `@` completion & per-PR drafts (`ui/modals.rs`) | done | Stage d |
| Approve held GitHub Actions runs (fork / first-time contributor PRs): merge box and Checks tab row, `ctrl+k` command with a confirm | Merge box and Checks tab row with a button, plus a `⌘K` command, shown only when the head commit has `ACTION_REQUIRED` check suites and the viewer can write (`github.rs`, `ui/pr_view.rs`) | done | |
| Draft/Ready toggle (`W` + confirm) and Close PR (`X` + confirm) | GPUI confirm modal + GraphQL/REST mutations (`ui/modals.rs`, `github.rs`) | done | Stage d |
| Reviewer picker modal (`r` in PR view, cached people per org, multi-select `space`, optimistic update) | GPUI reviewer picker modal with search, checkboxes & optimistic updates (`ui/modals.rs`, `cache.rs`) | done | Stage d |

## Cache, Refresh & Warm-up (Stage e)

| TUI Feature | GPUI Equivalent | Status | Notes |
|---|---|---|---|
| Shared disk cache (`~/.cache/sup/prs.json`, `meta.json`, `prs/<key>.json`, `people/<owner>.json`, `img/<sha1>`) | Shared schema & paths with the terminal app (`core/src/cache.rs`, `images.rs`) | done | Stage e |
| Two-step refresh: parallel shard discovery (desc+asc) → partial rows → aliased batch fetch of changed/new PRs → prune closed | Implemented in `ui/mod.rs` + `github.rs` using dedicated blocking I/O threads | done | Stage a/e |
| Coalesced list cache saves (`500ms` debounce) | Debounced background atomic write (`mark_prs_dirty`, `save_cached_prs`) | done | Stage e |
| Auto-refresh (every 2m) + focus refresh (after 30s) + freshness footer | GPUI periodic timers (`2m` refresh, `30s` clock tick) + window activation focus refresh | done | Stage e |
| Hover prefetch (`150ms` cursor rest) + background warm-up (6 concurrent, nearest cursor first, raw patch only until opened) | `schedule_hover_prefetch` + `enqueue_warm` / `pump_warm` + `build_warm_queue` (`cache.rs`, `ui/mod.rs`) | done | Stage e |
| Disk cache pruning (14 days max age for PRs and images) | Background startup `prune_disk_caches()` task (`cache.rs`) | done | Stage e |
