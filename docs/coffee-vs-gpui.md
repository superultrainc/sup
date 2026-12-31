# Sup in GPUI, Blood and Coffee

Measured on cardinal (Mac mini M6, 30 Hz display) on 2026-12-31 with `scripts/compare_desktop.py`.
The table is `compare_desktop.py show`; the raw numbers are in `coffee/bench/numbers.json`.

```
Sup: GPUI vs Blood vs Coffee

lower is better                          GPUI       Blood      Coffee

BUILD
 clean release build                     84 s        10 s        36 s
 binary                                9.7 MB      5.5 MB      5.0 MB

LAUNCH
 start to first frame                  162 ms      163 ms       99 ms

AT REST
 memory                                 47 MB       59 MB       28 MB
 peak memory                            82 MB      106 MB       63 MB
 CPU over 10 s                        0.016 %     0.032 %     0.015 %

KEYS AND SCROLL (main-thread CPU per input)
 list: j/k, median                    3.96 ms     2.35 ms     1.77 ms
 open a PR, CPU until settled          132 ms       89 ms       35 ms
 conversation scroll, median          2.38 ms     1.08 ms     0.57 ms
 diff scroll, median                  2.26 ms     1.93 ms     0.97 ms
 diff scroll, p99                     4.16 ms     4.10 ms     1.90 ms
 diff scroll, worst                   4.80 ms     4.31 ms     2.10 ms

A 12,600-ROW DIFF (sup#62)
 open Files, CPU until settled          34 ms       30 ms       22 ms
 scroll 19,200 pt, average            3.83 ms     2.95 ms     1.42 ms
 scroll, p99                          9.43 ms    10.54 ms     4.33 ms
 scroll, worst                       19.86 ms    12.46 ms     4.58 ms
 memory after scrolling                 89 MB      100 MB       69 MB

last measured 2026-12-31 17:44
```

## What was compared

| | Build | Source |
|---|---|---|
| GPUI | plain `cargo build --release` | `main`, 1.1.5 |
| Blood | the race's shipped binary, with LTO **and PGO** | race commit `3f2ce03`, Dec 23. Older than `main` |
| Coffee | plain `cargo build --release` | this branch |

PGO favours Blood: neither of the others has it. Its clean build was timed without PGO, from an empty cache; the script that
ships it builds several times to train the profile.

## How

- Same demo data, a 1360 × 860 window and the opaque material. No real token reaches a measured app.
- `scripts/probe.m` is loaded into each app. It sends real AppKit key and wheel events and reads the main
  thread's CPU time between them, so the result doesn't depend on how an app draws. It counts GPU commits only to
  prove that each input drew something.
- Launch: 15 rounds, the three apps in turn, median. From process start until the first GPU frame is done and
  the window is visible. The binaries were already in the disk cache.
- The long diff is a real one (superultrainc/sup#62), read from a cache. Three rounds, in turn.
- Build times are clean builds into an empty target directory with nothing else running.

## Read with care

- **Opening a PR** is not like for like. GPUI and Blood animate it (16–17 frames); Coffee switches at once (2–4).
- **Launch moves in steps of 33 ms**, one frame of this 30 Hz display. Blood's 131 → 163 ms between two sessions is
  one such step, not a change in Blood.
- **Coffee sent the GPU 109–114 frames for 120 scroll inputs.** Every one without a frame is where the demo scroll
  turns around, back to the picture before. Coffee skips the GPU when a surface already holds the picture, which fits,
  though the skip itself wasn't traced.
- **The long diff's rare characters** are looked up on a background thread after Files opens. The table counts only the
  main thread, so that work (about 20 ms, once per diff) isn't in it.
- **Warming the page's fonts after launch was tried**: opening the first PR took 28 ms instead of 32, for 34 ms more CPU
  overall. Not used.
- **PGO was tried on Coffee** (trained on the demo data): 3–8 % less CPU on keys and scrolling, nothing at launch. Not
  used, so the build stays one step.
- **CPU per input is not latency.** Key-to-screen time wasn't measured.
- **GPU time and energy** weren't compared.
- **Coffee does less**: no in-app updater, no Liquid Glass panes, no page animations
  ([full list](coffee-rewrite.md#not-in-the-coffee-app)). Part of its lead may come from that.
- **Coffee's binary was 6.5 MB** until macOS took over decoding pictures (ImageIO) and SVGs (WebKit) from the
  `image` and `resvg` crates. Speed and memory didn't change. A 1200 × 900 PNG now takes 3 ms on a worker instead
  of 1; pictures that need shrinking take less than half as long.
- **WebKit draws SVGs**, because macOS's own SVG code misplaces text in badges. It is loaded the first time a PR shows
  an SVG that isn't cached, and let go 3 s after the last one. So its cost isn't in
  the numbers above: a PR with three badges took about 8 MB and 60 ms of CPU more in a debug test build, WebKit's own
  helper process not counted.
- **Laying out GitHub's HTML** made opening a PR about 3 ms dearer than our own Markdown did, and scrolling it cheaper.
