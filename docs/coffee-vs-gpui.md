# Sup in GPUI, Blood and Coffee

Measured on cardinal (Mac mini M6, 30 Hz display) on 2026-12-31 with `scripts/compare_desktop.py`.
The table is `compare_desktop.py show`; the raw numbers are in `coffee/bench/numbers.json`.

```
Sup: GPUI vs Blood vs Coffee

lower is better                          GPUI       Blood      Coffee

BUILD
 clean release build                     84 s           —        46 s
 binary                                9.7 MB      5.5 MB      6.5 MB

LAUNCH
 start to first frame                  164 ms      131 ms      127 ms

AT REST
 memory                                 47 MB       60 MB       31 MB
 peak memory                            82 MB      107 MB       66 MB
 CPU over 10 s                        0.015 %     0.033 %     0.016 %

KEYS AND SCROLL (main-thread CPU per input)
 list: j/k, median                    4.26 ms     2.42 ms     1.76 ms
 open a PR, CPU until settled          128 ms       78 ms       32 ms
 conversation scroll, median          2.30 ms     1.21 ms     0.71 ms
 diff scroll, median                  2.21 ms     1.89 ms     1.24 ms
 diff scroll, p99                     4.12 ms     3.53 ms     4.74 ms

A 12,600-ROW DIFF (sup#62)
 open Files, CPU until settled          35 ms       30 ms       35 ms
 scroll 19,200 pt, average            3.72 ms     2.87 ms     1.77 ms
 scroll, p99                          9.00 ms    12.02 ms     3.11 ms
 memory after scrolling                 90 MB      101 MB       72 MB

last measured 2026-12-31 15:35
```

## What was compared

| | Build | Source |
|---|---|---|
| GPUI | plain `cargo build --release` | `main`, 1.1.5 |
| Blood | the race's shipped binary, with LTO **and PGO** | race commit `3f2ce03`, Dec 23. Older than `main` |
| Coffee | plain `cargo build --release` | this branch |

PGO favours Blood: neither of the others has it. Blood's clean build wasn't timed.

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
- **CPU per input is not latency.** Key-to-screen time wasn't measured.
- **GPU time and energy** weren't compared.
- **Coffee does less**: no in-app updater, no Liquid Glass panes, no page animations
  ([full list](coffee-rewrite.md#not-in-the-coffee-app)). Part of its lead may come from that.
