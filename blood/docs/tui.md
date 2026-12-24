# Blood TUI (`blood/blood/tui/`)

Stopped 2026-12-23: the Rust version was chosen and Blood stays on its branch. Live GitHub paths are tested only against `tools/fakegh.py` on 127.0.0.1.

## Features against `baseline/tui`

"cells": pty cell diff of text, colour and attributes, 0 differences (`tools/cellshot.py`, demo data).
"fake": `tools/livetest.py` against the fake server.

| Area | State | Checked |
|---|---|---|
| List, selection, sort, filter, preview | done | cells |
| Detail: conversation, diff, commits, checks, search | done | cells |
| Palette, help, confirm, merge, comment, reviewer picker, mouse | done | cells |
| Feedback, update screens, workflow approval | done | cells, fake |
| Sign-in (device flow, gh), sign out, star, checkout, `sup update` | done | fake |
| Live data, cache, refresh, `--mine`, PR argument, errors | done | fake |
| Writes (approve, merge, comment, request changes, reviewers, draft, close) | done | fake (request log) |
| Images: half blocks, kitty (incl. GIF), gallery, image tables, disk cache, binary sizes | done | cells (blocks and `--kitty`, demo), fake |
| Resize, open link, copy (pbcopy, wl-copy, xclip, xsel, OSC 52) | done | cells; OSC 52 not run |
| Light theme, 256/16 colours, NO_COLOR, 80x24, 60x20, 40x12 | done | cells |
| Terminal modes: at start, SIGTSTP/fg, q, Ctrl+C, TERM, HUP, INT, QUIT, ABRT, SEGV | done | `tools/modes.py` |
| Mouse: rows, wheel in list/preview/conversation/diff, tabs, tree, modals, help | done | cells; input sent only if the app enabled the mouse |
| Clickable links | none in either build | |
| curl missing, too old, killed, cut off | done, message shown | fake curl (`livetest.py curl_failures`) |

## Known differences

- SIGTERM, SIGHUP, SIGINT from outside: the terminal is restored but the app does not wait for writes in
  flight; the Rust build quits gracefully. Ctrl+C typed in the app does wait.
- SIGQUIT, SIGABRT, SIGSEGV: Blood restores the terminal, the Rust build leaves it raw.
- SIGTSTP: Blood restores the terminal and redraws on `fg`; the Rust build stops with its modes on.
- Blood asks for in-band resize reports (mode 2048); the Rust build does not.
- Checkout compares the folder owner with the owner of `$HOME`, not the effective uid.
- **Runtime dependency the Rust build lacks: the system `curl`, 7.43 or newer** (`data-raw`; a floor read
  from curl's changelog, only 8.7.1 run here). Blood's TLS is unaudited, so no token goes through it.

## Platforms (release, `tools/release.sh OUT TARGET`)

| Target | State | Floor |
|---|---|---|
| aarch64-apple-darwin | builds, run and tested | macOS 11.0 (vtool), apple-m1; 11 to 15 not run |
| x86_64-apple-darwin | builds, not run (no Rosetta) | macOS 11.0, baseline x86-64 |
| x86_64-unknown-linux-musl | links, not run | static, baseline x86-64 |
| aarch64-unknown-linux-musl | links, not run | static, armv8.0 |
| *-linux-gnu | link fails: no glibc sysroot | not shipped today |

Linux check for later: copy `tools/linux_smoke.py` and `linux_smoke.expected.txt`, run
`python3 -I linux_smoke.py ./sup`. Recorded from the Rust build on macOS; the Blood build passes it.

## Live requests with a real token

None found. Every run was `--demo` or against 127.0.0.1 with a test token. Before 01:23 some bench and
rowdiff runs kept the real `HOME` (so `gh` config was reachable); they were `--demo` or parse-only and the
demo data has no http URL.

## Checks

`python3 -I blood/blood/tui/tools/cellshot.py diff <rust> <blood> --size WxH [--scenario a,b] [--kitty] [--env K=V] [-v]`

`python3 blood/blood/tui/tools/livetest.py <blood> [case...]`

All 19 scenarios at 130x44, a release of fbddb5a against `bin/rust/sup` (aaada8a): 0 of
1573000 cells differ, and the mouse script at 200x50 adds 0 of 560000. The nine exit cases of `modes.py` pass.
All 20 `livetest.py` cases passed on the same source built without `--release`; `quit_keeps_writes`,
`terminal_modes`, `mouse`, `images` and `kitty_images` were run again on the release.

## Measured

### Last: df54995 (committed, not installed; bin/blood/sup is still a2ecbe5)

Changes since a2ecbe5: the grid is filled through a slice (cc0bd2c), widths of ASCII and box glyphs skip the
grapheme walk (e5f4c0d), worker threads start with the first job (df54995).

M instructions per key, release, median of 5 interleaved runs under `bench/quiet.sh`. Rust is `bin/rust/sup` 3ef1d75.

| key | 120x40 Rust | a2ecbe5 | df54995 | 200x55 Rust | a2ecbe5 | df54995 |
|---|---|---|---|---|---|---|
| startup | 55.52 | 36.49 | 36.48 | 56.80 | 38.63 | 38.32 |
| enter | 3.83 | 2.37 | 1.90 | 4.90 | 3.51 | 2.64 |
| detail tab (14) | 1.56 | 1.41 | 1.10 | 2.07 | 1.36 | 1.27 |
| detail tab (19, 20, 21) | .94 .73 1.63 | .83 .88 .99 | .76 .61 .92 | 1.19 .91 2.49 | 1.12 1.29 1.39 | 1.05 .86 1.32 |
| list j/k | 0.35 | 0.39 | 0.35 | 0.46 | 0.60 | 0.50 |
| `/` | 0.34 | 0.48 | 0.44 | 0.45 | 0.70 | 0.60 |
| esc to list | 1.02 | 1.23 | 1.19 | 1.62 | 2.48 | 2.39 |
| filter `f` `i` `x` | 1.17 .93 .68 | 1.14 1.19 .88 | 1.12 1.16 .84 | 1.52 1.19 .87 | 2.34 1.85 1.22 | 2.25 1.78 1.14 |
| G, g | .92 .92 | 1.06 1.07 | 1.02 1.03 | 1.54 1.54 | 2.27 2.30 | 2.17 2.19 |
| whole script | 77.5 | 57.9 | 55.9 | 87.2 | 72.2 | 68.4 |

Idle footprint (demo, 3 runs, MB): Rust 3.67 3.64 3.72; a2ecbe5 4.52 4.52 4.53; df54995 4.47 4.50 4.42. The lazy
thread start in df54995 therefore gains nothing measurable here (at most about 2%). Throwaway builds with the forks
removed measured 3.63 (none) and 3.70 (one reader and the writer), so the threads do cost memory. A guess, not
checked: the demo queues a job at start (pictures), which starts all seven.

Checks on this build: 0 cells differ over all 19 scenarios at 130x44 and the 200x50, 40x12, 60x20 and 200x55 sets;
`modes.py` nine exits ok; all 24 `livetest.py` cases ok; unit tests ok. Against 3ef1d75: Rust moved on afterwards
and was not re-measured.

Behind Rust: list j/k and `/` at 200x55, `/` at 120x40, and keys that redraw the whole list at 200x55.

### a2ecbe5 (installed)

With 4069e4b and a2ecbe5, release, median of 5 interleaved runs: list j/k 0.39 / 0.60M (120x40 / 200x55), `/`
0.48 / 0.70, esc 1.22 / 2.47, `f` 1.14 / 2.34, `i` 1.19 / 1.84, `x` 0.87 / 1.22, G 1.06 / 2.27, whole script
57.9 / 72.1M. All 19 scenarios at 130x44 and the other sizes: 0 cells different; `modes.py` and all 21 `livetest.py`
cases ok.

### fb4fe8f

M instructions per key, median of 5 interleaved runs under `bench/quiet.sh` (`target-blood-tui/perkey.py`), against
`bin/rust/sup` aaada8a-or-later as installed at the time:

| | 120x40 Rust | 120x40 Blood | 200x55 Rust | 200x55 Blood |
|---|---|---|---|---|
| list j/k | 0.61 | 0.48 | 0.89 | 0.81 |
| detail j | 0.86, 0.82 | 0.80, 0.73 | 1.10, 1.07 | 0.73, 0.67 |
| detail ctrl-d | 0.50, 0.34 | 0.31, 0.19 | 0.82, 0.64 | 0.50, 0.27 |
| detail tab (19, 20, 21) | 1.21, 0.75, 1.67 | 0.86, 0.91, 1.02 | 1.71, 0.95, 2.89 | 1.19, 1.35, 1.45 |
| `/` | 0.60 | 0.59 | 0.88 | 0.93 |
| whole script | 83.3 | 60.2 | 97.0 | 77.1 |

Checks on this binary: 0 cells different over all 19 scenarios at 130x44 and over 200x55, 200x50, 60x20 and 40x12
subsets; `modes.py` nine exits ok; all 20 `livetest.py` cases ok (the hostile cases allow `ESC[K`, which the
renderer now writes).

Still more work than Rust (200x55): esc to the list 2.69 vs 1.79, G/g 2.5 vs 1.78, filter `i` 1.99 vs 1.37, `x`
1.36 vs 1.01, `f` 2.59 vs 1.76, the second tab press 1.35 vs 0.95. These are keys that redraw the whole list. One
experiment on G/g at 200x55: the 15.7 KB write is about 0.8M of 2.56M, so most of it is in the app, and the
in-process stage timings do not account for all of it. Not pursued.

First byte: the first local date (libc reads the zone file, about 300 us) now happens after the first frame. The
wall-time first-byte numbers on this Mac spread too widely (0.3 to 6 ms for one binary) to show the effect.

### Earlier

Per key, M instructions at 120x40, the harness's key script, median of 5 interleaved runs under `bench/quiet.sh`:

| | Rust aaada8a (PGO) | Blood 9a51089 | Blood fbddb5a |
|---|---|---|---|
| startup | 55.63 | 35.99 | 35.63 |
| detail j (two presses) | 0.86, 0.83 | 1.56, 1.51 | 0.99, 0.93 |
| detail ctrl-d (two) | 0.51, 0.34 | 0.83, 0.63 | 0.64, 0.48 |
| detail tab (three) | 1.21, 0.75, 1.67 | 2.96, 1.50, 1.81 | 2.46, 1.17, 1.13 |
| list j/k | 0.61 | 0.85 | 0.68 |
| whole script | 83.2 | 76.1 | 66.4 |

Rust is still lower on list j/k, detail j and ctrl-d, the first two detail tabs and `/`.

Where the gain came from: `Host.write` returned to the app each time the pty's buffer filled and redid its signal
and fd setup per piece (files j/k 1755 -> 1331K per key with only this changed, single run);
`std.os.term_exit_write_bounded` does that once. Box glyphs no longer build a grapheme string per cell (no-op key
968 -> 592K). A terminal that stops reading behaves as before: SIGTERM still ends sup, and it goes on when read again.


PGO (demo key tour at 160x50, `instructions retired`, median of 3): full LTO 371.5M, `--opt 3 --lto thin` with
PGO 368.4M. Under 2%, so the release has no PGO. Diff tab on `diff_5k.patch`, best of 7: layout 5145 -> 856 us.

`results/20261223-010506.json` (commit c6f2cd6) is stale: that build lacked most features. Do not quote it.

### Hostile text and the renderer's own erase

`leaks()` in `livetest.py` accepts `ESC[K` only with a cursor move or an SGR reset right behind it, and `ESC[2J`,
`ESC[2K` only after their reset. `hostile_erase` puts erase, style and cursor sequences (ESC and U+009B, in three
JSON spellings, raw in the patch and in an error body) into the sample data and requires 12 screens to be byte for
byte what the same text without ESC and U+009B gives (`[K` stays, as visible text). The renderer erases only where
the rest of the row is spaces with no background or attribute, at least four columns, never after the last column,
and with SGR reset first, so a terminal with or without background-colour erase shows the same.

## Blood gotchas found in the last round

- Writing a cell grid through `v.slice_mut(a, b)` is about 2.5x cheaper than indexing the Vec. `mut x` is not a slice expression.
- Widths of ASCII and box drawing need no grapheme walk; `canvas_tests.blood` checks the shortcut against the walk.
- `fork` cannot outlive its scope. To start threads late, `ui_loop` returns to `run`, which opens the scope and calls it again.
