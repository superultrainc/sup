<picture>
  <source media="(prefers-color-scheme: dark)" srcset="sup-negative.svg">
  <img alt="sup" src="sup-positive.svg" width="200">
</picture>

[![macOS](https://img.shields.io/badge/macOS-Apple%20Silicon-000000?logo=apple&logoColor=white)](https://github.com/superultrainc/sup/releases)
[![Rust](https://img.shields.io/badge/Rust-GPUI%20%2B%20terminal-DEA584?logo=rust&logoColor=white)](Cargo.toml)
[![Release](https://img.shields.io/github/v/release/superultrainc/sup)](https://github.com/superultrainc/sup/releases)
[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](LICENSE)

A fast GitHub PR review client — available as a **native macOS desktop app** (Rust + GPUI) and a **terminal UI** (Rust). Both are built on the shared crate in [`core/`](core/).

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="gpui-screenshot-dark.png">
  <img alt="Sup for macOS screenshot" src="gpui-screenshot-light.png">
</picture>

[▶ Watch the 1080p60 demo video](https://github.com/superultrainc/sup/releases/download/v1.0.0/sup-demo.mp4)

## Requirements

- **macOS Desktop App (`Sup.app`)**: Sign in directly with GitHub in your browser (OAuth Device Flow) or reuse an existing [`gh`](https://cli.github.com/) CLI login (`gh auth login`). `gh` is only needed for local branch checkout and merge-queue merges.
- **Terminal UI (`sup`)**: The same: it reuses your `gh` login, or signs you in from the browser on first run. `gh` is only needed for checkout and merge-queue merges.

## macOS Desktop App (`Sup.app`)

A native GPU-accelerated macOS desktop app in [`gpui/`](gpui/) that shares keybindings, auth, and disk cache (`~/.cache/sup`) with the CLI.

### Download

Download the signed & notarized Apple Silicon build (`.dmg` or `.zip`) from [GitHub Releases](https://github.com/superultrainc/sup/releases/latest), open the DMG, and drag **Sup** to **Applications**.

### Build from source

Requires Rust (stable) and macOS 13+:

```bash
gpui/scripts/bundle-macos.sh --out /Applications/Sup.app
open /Applications/Sup.app
```

Or try it without GitHub auth using built-in demo data:

```bash
cargo run --release --manifest-path gpui/Cargo.toml -- --demo
```

### Desktop highlights

- **Fast & lightweight**: Native Rust + GPUI Metal renderer (~10 MB `.app` bundle, instant cached PR opens, background PR warming, near-0% idle CPU).
- **Liquid Glass & 34 themes**: Dark and light themes (`⌘,` or `⌘K` → Theme), Liquid Glass / Frosted / Opaque materials, configurable UI and code fonts, and a matching dynamic macOS app icon.
- **Side-by-side preview & full PR view**: Press `Space` for an animated preview pane (drag its edge to resize, double-click to reset) or `Enter` for the full PR view — Conversation (Markdown, GFM tables, inline images + lightbox), Files changed (split/unified syntax-highlighted diffs with word-level highlights, inline review threads, file tree, binary sizes), Commits, and Checks.
- **Full review actions**: Approve (`A`), request changes (`D`), comment (`M`), convert to draft / ready (`W`), close (`X`), merge (`m` or top-right split menu), manage reviewers (`r`), and click any PR title to copy it.
- **Open GitHub PR links in Sup**: Sup offers to set this up after you sign in, or use `Sup → Open GitHub PR Links in Sup…` (or `⌘K`). The browser extension redirects `github.com/<owner>/<repo>/pull/<n>` links straight to Sup via `sup://` before the page loads.
- **Claude Code links open in Sup**: The same screen can add a rule to `~/.claude/CLAUDE.md` so PR links in Claude Code go straight to Sup, with no browser in between. To add it by hand, paste:
  ```md
  In Claude Code, write GitHub PR links in chat as `[repo #123](sup://github.com/owner/repo/pull/123)` so they open in Sup. Keep https links in PRs, commits and anything teammates read.
  ```
- **Open in Rex, Herdr or T3 Code**: Press `e`, or click the terminal icon on a PR, to open it with its link typed in but not sent. `⌘K` lists the apps you have; the one you pick is used from then on. Rex and Herdr start Claude Code in auto mode, in a separate git worktree under `~/.sup/worktrees`, so your checkout isn't touched; this needs a local clone (see `SUP_DEV_DIR`). To remove one, run `git worktree remove ~/.sup/worktrees/<owner>/<repo>-<number>` in your clone.
- **Command Palette & Feedback**: Press `⌘K` for any action, `?` for searchable keyboard shortcuts, or click `Feedback` to file an issue directly in `superultrainc/sup`.

---

## Terminal UI (`sup`)

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="screenshot-dark.png">
  <img alt="sup TUI screenshot" src="screenshot-light.png">
</picture>

### Install

```bash
curl -sSL https://raw.githubusercontent.com/superultrainc/sup/main/install.sh | bash
```

This installs a prebuilt binary for macOS or Linux, on Intel or ARM. The Linux builds are static, so they run on any distribution.

Or build it with Rust (requires manual shell setup):
```bash
cargo install --git https://github.com/superultrainc/sup sup --locked
```

`go install` no longer works: the terminal app is written in Rust now. If you installed it that way, run the script above once and delete the old binary (`which -a sup` lists every copy).

If using `cargo install`, add this to your `~/.zshrc` or `~/.bashrc` for auto-cd after checkout:
```bash
sup() {
  local sel dir rc
  sel=$(mktemp) || return
  SUP_SELECTION_FILE="$sel" command sup "$@"
  rc=$?
  dir=$(cat "$sel" 2>/dev/null)
  rm -f "$sel"
  [[ -n "$dir" ]] && cd "$dir"
  return $rc
}
```

## Usage

```bash
sup          # Show PRs from your GitHub organizations (auto-detected)
sup --mine   # Show PRs you're involved in (authored, reviewing, mentioned)
sup 42                                   # Open PR #42 of the repo you're in
sup acme/web#42                          # Open a PR by owner/repo#number
sup web 42                               # Repo name or unique part of it (from listed PRs)
sup https://github.com/acme/web/pull/42  # Open a PR by URL
```

### Updating

```bash
sup update     # Download the latest release, verify its checksum, replace this binary
sup --version
```

Or pick "Check for updates…" from the `ctrl+k` palette to see what's new, install it and restart in place.

Once a day sup checks GitHub in the background and shows `sup vX.Y.Z available · sup update` in the footer. It never installs on its own, and you can skip a version from the palette's dialog. Set `SUP_NO_UPDATE_CHECK=1` to turn the check off. If you installed with `cargo install`, run that command again instead.

Tab completion (zsh) suggests PRs from the last listing; `sup web <tab>` lists just that repo's PRs. `install.sh` sets it up; otherwise add this to `~/.zshrc`, after `compinit` if you have one:
```bash
source <(sup --zsh-completion)
```

**Zero config required** - sup automatically detects your GitHub organizations.

Select a PR and press Enter to open it. To check it out locally, pick "Checkout PR" from the `ctrl+k` palette.

The palette also has the rarer commands: approve held GitHub Actions workflows on the open PR, copy a PR's title, send feedback (opens an issue in this repo), star sup, and sign out.

PRs are listed most recently updated first, with drafts at the bottom. To sort by any column, type `sort` in the `ctrl+k` palette; pick the same column again to reverse it. The header marks the sorted column.

### Filtering

Repo, author/reviewer, status, and free text combine — each one narrows the list further.

- `p` / `P` steps through the repos present in the loaded PRs; the cycle passes through an unfiltered position to clear it.
- `#name` in the filter box (`/`) matches a repo exactly.
- `Esc` clears every active filter at once.

## Keybindings

| Key | Action |
|-----|--------|
| `j` / `↓` | Move down |
| `k` / `↑` | Move up |
| `g` | Go to top |
| `G` | Go to bottom |
| `space` | Preview pane: the list narrows to the left and the selected PR's Conversation tab shows on the right. `ctrl+d` / `ctrl+u` or the mouse wheel scroll it, clicking it opens the full PR view. Needs a terminal at least 100 columns wide |
| `/` | Filter PRs (prefix `#` repo, `@` reviewer, `!` author) |
| `s` / `S` | Cycle status filter (forward / back) |
| `p` / `P` | Cycle repo filter (forward / back) |
| `a` | Filter to your PRs |
| `r` | Filter to your review requests |
| `o` | Open PR in browser |
| `O` | Open every listed PR in browser |
| `c` | Copy PR link to clipboard |
| `v` | Full PR view: conversation (description, checks, reviews, comments) and a syntax-highlighted diff with review threads inline |
| `d` | Open the PR view on its diff (Files changed tab) |
| `m` | Merge PR: pick squash / merge commit / rebase, delete the branch, or enable auto-merge |
| `A` | Approve PR (with `y`/`n` confirm) |
| `D` | Request changes — write the body in a modal (`@` completes people, `ctrl+s` sends) |
| `M` | Comment on PR — same modal as `D` |
| `W` | Convert PR to a draft, or mark a draft ready for review (with `y`/`n` confirm) |
| `X` | Close PR (with `y`/`n` confirm) |
| `?` | Toggle full help overlay |
| `ctrl+k` | Command palette: type to find any action, `enter` runs it (works in the PR view too) |
| `q` / `Esc` | Quit |

Terminals don't pass `Cmd` to TUI apps, so to use `Cmd+K` map it to `ctrl+k` in your terminal. Ghostty: `keybind = cmd+k=text:\x0b`. kitty: `map cmd+k send_text all \x0b`.

### PR view

`v` opens a full-screen view of the selected PR, laid out like GitHub's PR page. `tab` / `shift+tab` or `1`–`4` switch tabs:

- **Conversation**: the description, then a timeline of comments, reviews, pushed commits, and review threads (resolved ones folded), ending with a merge box (review, checks, conflicts). Reviewers, assignees, and labels sit in a sidebar on wide terminals.
- **Files changed**: syntax-highlighted diff with word-level change highlights and review threads inline under their lines, plus a file tree on wide terminals. Lockfiles and very large diffs start collapsed.
- **Commits**: commits grouped by day.
- **Checks**: every check on the latest commit, failures first.

| Key | Action |
|-----|--------|
| `j` / `k`, `ctrl+d` / `ctrl+u`, `space` | Scroll |
| `/` | Search the current tab (`enter` keeps it, `esc` cancels or clears) |
| `[` / `]` | Previous / next item (Conversation, Commits) or file (Files) |
| `n` / `N` | Next / previous search match; without a search, next / previous review thread (Files) |
| `s` | Cycle layout: auto → split → unified |
| `w` | Toggle line wrapping |
| `x` | Collapse / expand the current file |
| `r` | Request or remove reviewers (type to filter, `enter` requests the highlighted person, or `space` toggles several and `enter` saves them) |
| `m` | Merge (`↑`/`↓` method, `b` delete branch, `a` auto-merge, `!` admin bypass when allowed) |
| `d` | Jump to Files changed |
| `R` | Reload |
| `esc` | Back to the list |

`A`, `D`, `M`, `W`, `X`, `o`, and `c` work from here too.

The mouse works too: click a tab to switch, click a file in the tree to jump to it, and scroll with the wheel. In the list, click a PR to select it and click it again to open it. Hold Option (or Shift, depending on your terminal) to select text.

Images in descriptions and comments render inline. Terminals with the kitty graphics protocol and Unicode placeholders (kitty, Ghostty, Rex) get full-resolution images; others get a truecolor half-block preview. Detection is automatic; set `SUP_IMAGES=kitty` or `SUP_IMAGES=blocks` to force one.

PRs open instantly once cached. In the background, sup warms every listed PR (nearest the cursor first), keeps a disk cache in `~/.cache/sup/prs`, and refreshes what's open. A PR is only refetched when its `updatedAt` changes, and its diff only when the head commit does.

## Configuration (optional)

| Variable | Description | Default |
|----------|-------------|---------|
| `SUP_ORG` | Override org detection (comma-separated) | auto-detected |
| `SUP_DEV_DIR` | Override repo location search | auto-detected |
| `SUP_IMAGES` | Image rendering: `kitty` or `blocks` | auto-detected |
| `SUP_NO_UPDATE_CHECK` | Set to `1` to skip the daily update check | unset |

Repos are automatically found in: `~/Development`, `~/dev`, `~/projects`, `~/code`, `~/src`, `~/repos`, `~/github`, `~/git`, `~`

## Development

| Path | What it is |
|------|------------|
| `core/` | GitHub client, cache, filters, diff parsing and highlighting, shared by both apps |
| `tui/` | Terminal app (`sup`) |
| `gpui/` | macOS desktop app |
| `coffee/` | Experiment: the desktop app rebuilt on [Coffee](https://instant.coffee). Not released. See [docs/coffee-rewrite.md](docs/coffee-rewrite.md) |

The `coffee/` app is Made with Coffee: https://instant.coffee

`make dev` runs the terminal app on sample data, `make test` and `make lint` check it, and `make install` puts it in `~/.local/bin`.

Set the new version in `Cargo.toml` first. Pushing a `v*` tag builds the terminal app for all four platforms and publishes the release once every archive and `checksums.txt` is attached. The desktop app is added with `gpui/scripts/release-macos.sh --publish`; push the tag first, or the script creates it on `main` itself.
