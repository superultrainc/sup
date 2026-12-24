# blood-desktop notes (agent A: list, PR view, preview, keys, search, bench hooks, main/state)

Code: `blood/blood/desktop/` (package `supd`). Agent B's rows: `notes/blood-desktop-b.md`. Agent C: live data, sign-in, remote images, updater, URLs, menus, icon, materials, star effect.
Build in a private mirror: `/tmp/sup-blood-desk/b.sh build` (core from git HEAD; `SRC=<dir>` builds a `git archive HEAD blood/desktop` copy while others are mid-edit).
Release binaries: `blood/blood/desktop/build.sh OUT` writes `OUT` (ships, no bench driver or probe hooks) and `OUT-bench`, each PGO-trained on its own source; installed as `bin/blood/sup-desktop[-bench]` (see `bin/blood/VERSION`).
Screenshots: `results/desktop/`, baseline in `results/desktop/ref/`, all themes in `results/desktop/themes/` and `themes-sheet.png`.
Replay: `SUP_SCREENSHOT=x.png SUP_KEYS="j space d n" --demo`. With `SUP_REAL=1` a non-activating window is used and `click@x,y dbl@x,y down@x,y drag@x,y up@x,y move@x,y` are real queued NSEvents. `scroll@x,y` is the toolkit's wheel event.

NOT finished: rows below, in B's file or with C are still open.

## Features (A's rows)

| feature | state | gaps |
|---|---|---|
| window, PR list, header, footer, sort | done | GitHub icon approximate; material is C's |
| themes (34) | done | all render (34 distinct shots); not compared with baseline one by one |
| keyboard list navigation | done | |
| mouse click, double-click, sort header, tabs | done | real NSEvents; only the list, sort header and divider were driven, not every button |
| mouse wheel | partial | toolkit wheel event verified; a real NSEvent wheel could not be injected |
| preview pane + drag resize | done | real drag events; resize cursor not checked |
| text editing (AppKit table) | done | `edit_tests` pass |
| filter box and filter chips | done | |
| in-tab search (`/`, cmd-f) | done | |
| PR view: header, tabs, commits, checks | done | |
| PR view: conversation + markdown (`sup.markdown`) | done | italics drawn upright; code blocks not highlighted |
| PR view: files diff, tree, split/unified, wrap, collapse | partial | no image diffs (C) |
| review thread cards, tree counts, header counts, `n`/`N` | done | Reply, Resolve, Collapse are drawn and do nothing, as in the baseline |
| animations (stage slide, pills, search width, dialog pop) | done | detail is revealed at final width, the baseline reflows it; dialog tail settles ~100 ms later (`ui.motion` cannot relax its threshold for a 0..1 value) |
| images: budget never evicts one in view, evicted ones reload | done | first load can go over budget while pictures are still 21 pt tall; checked with 95 local images |
| macOS 13 / 14 | untested | built for 13.0; on 13 springs land at once (no display link in pkg/ui before 14) |
| command palette, theme picker, shortcut sheet | done | |

## Numbers (bench/quiet.sh, median of 3, launch of 7; `/tmp/sup-blood-desk/cmp.py <script> [fixture]`)

cpu ms, baseline gpui -> Blood. These are single-script runs, not the harness's `run.py`.

| step | baseline | blood |
|---|---|---|
| launch to first submit (7 reps) | 149.0 | 132.9 |
| key j / k | 1.42 / 0.95 | 0.47 / 0.47 |
| open_pr 1428 | 14.81 | 9.19 |
| key tab | 4.24 | 1.31 |
| scroll (interact) | 1.27 | 0.48 |
| cmd-k | 8.21 | 1.79 |
| open_pr 9002 (50k lines, fixed fixture, HEAD 4989cfc) | 177.89 | 21.17 |
| key tab to 50k diff | 40.95 | 3.51 |
| scroll 50k diff 60 / -60 / 600 | 1.68 / 1.29 / 2.10 | 0.63 / 0.55 / 0.71 |
| launch to submit, big fixture | 168.9 | 158.0 |
| binary bytes | 10,054,368 | 4,907,118 (build at 6f30a14) |

## Measured with glass on (bcc5b01, bench/quiet.sh, single runs unless noted)
Scripts in `/tmp/sup-blood-desk/` (lc.py, shipidle.py, idle/threads.py, ky.py, pc.py, pc3.py). Display is 1x at 30 Hz.

| | gpui | blood |
|---|---|---|
| launch cpu ms (1.5 s, median of 7) | 126.4 | 112.4 |
| launch footprint / peak MB | 53.2 / 85.4 | 61.4 / 102.0 |
| idle cpu % (10 s) | 0.014 | 0.036 |
| idle footprint / peak MB | 50.7 / 85.4 | 54.3 / 101.5 |
| interact keys+scroll, input to submit ms (median of 25) | 27.6 | 2.1 |
| input to present ms (median of 25) | 87.1 | 54.0 |

- Regressions: memory (+8 MB footprint, +17 MB peak at launch) and idle CPU. Cause of the memory gap not shown.
- Fast wheel bursts (pace.txt, `wheel 40 90 8`): Blood's main thread waits up to 32 ms (one 30 Hz frame) in nextDrawable and commits 25 frames; gpui waits 2.6 ms and commits 52. Same with 2 or 3 drawables (A/B, 2 reps each). Held keys: no wait, 30/30 frames.
- Idle CPU, stopped here (time box): Blood 146 context switches in 20 s, gpui 25 (`top`, one run). Rescue thread has 4.8 of ~6 ms CPU. A `sample` of it shows `std.sys.HostTelemetry.sample` (getrusage, sysctlbyname) under `pool_rescue_loop` (`pkg std`, rt/sync.blood); it runs only when work is held or queued or a width probe is set. Which of those, and what wakes it, is not known. Ruled out: the 10 ms monitor backoff (would be ~2,000 switches); blocked workers alone (repro costs ~8x less). No timer of ours runs in an idle demo window that I found, not traced per thread.
- Vendored quad shader fast path (execution time per frame): glass 1.55 -> 0.79 ms, opaque 0.80 -> 0.59; gpui 0.50 / 0.14.
- Diff scroll stops where gpui's does (`BASELINE_SCROLL_LIMIT`, keys.blood).

## Memory by category (bcc5b01, glass, in-process walk `/tmp/sup-blood-desk/mem/`, median of 5, 4 s after start)
- phys_footprint 58.6 vs gpui 53.2 MB; peak 101.7 vs 85.5 MB. Do not use `footprint`/`vmmap`: they hang (Developer mode off).
- malloc in use 35.0 vs 23.7 MB, but that counts pages nobody touched, so it does not rank the footprint gap. IOAccelerator 4.9 vs 10.3 MB, IOSurface 9.2 both.
- Blood's live allocations >= 64 KB (24.6 vs 14.5 MB): six 1 MB blocks from `std.rt.worker_try_enter_pool` (one per pool worker), about 5 MB of pkg/ui scene/frame vectors, 1.7 MB in `ui_metal_create`. ColorSync and CoreGraphics parts are the same on both sides.
- The worker blocks are NOT a 6 MB footprint cost: they are untouched arenas, kept after a join, and six workers add 0.86 MB footprint in a test program (`/tmp/sup-blood-desk/exp/arena`). On-demand workers can only improve idle CPU.

## Wheel burst (bcc5b01, pace.txt)
- Blood: 25 committed, 24 shown in 0.72 s on a 30 Hz display, largest gap 33.3 ms, so no refresh skipped; main thread waits up to 32 ms in nextDrawable. gpui: 52 committed/shown, wait 2.6 ms. Last wheel event (scheduled time) to the first frame presented after it: Blood median 121 ms (p90 126, n=10) vs gpui 75 ms (p90 97, n=9), so Blood IS later; row 43 stays open. Blood's driver also delivers the last event 25 ms late (main thread waiting), gpui 3 ms. Scripts in `/tmp/sup-blood-desk/wheel/`; 20 bursts each still to do. No change made.

## Not verified
- Live (non-demo) window: never used by hand.
- Allocations: a warm list key frame does ~67 mallocs on the main thread, 1 from the app binary (the bench's own event post), the rest system frameworks. Conversation scroll frames had 1-7 from the app binary, not traced. No `@budget` annotations.
- `blood lint` is not clean: desktop warnings remain at cf59a3d, including `silent_catch` in `images.blood` and `logo.blood` (A) and some in B's files.
- Before glass was on from the start: footprint 49.8 vs 51.0 MB, peak 96.5 vs 85.8 MB. The peak is a launch transient. Under malloc stack logging Blood holds two 10.5 MB Launch Services database copies (loaded by macOS input-source setup on the first event), the baseline one: probably the gap, not proven.
- Not done: click-walk test over every screen and dialog; real NSEvent wheel/trackpad with momentum; right-click parity; scroll p99 spikes on the 50k diff.

## Token safety (RULES.md "Tokens")
- `core/http.blood` (edited by desktop A at 4989cfc): a token is sent only over HTTPS to github.com, api.github.com, raw.githubusercontent.com (plus the dummy `test-token` to 127.0.0.1 in tests); with a token curl follows no redirect, `send_all` follows it without one.
- Every launch script here sets the fake token, empty `GH_CONFIG_DIR` and throwaway XDG (`/tmp/sup-blood-desk/safeenv.sh`, `desktop/check_head.sh`).
- The 50k/5k numbers measured before 01:30 on 12-23 are invalid; the rows above are re-measured (n=3).

## Row 43 and repaint (07b2a01)
- Drawable gate: the runner leaves the scene unbuilt while 2 drawables are queued; never blocks. 20 bursts per variant, medians: wheel to screen 115 -> 91 ms (gpui 76), held keys 81 -> 79 (gpui 103), single key to screen 56 -> 53 (gpui 81). Held at 1 queued halves frames; 3 drawables no better, +2.8 MB peak at 1x (18.7 MB a drawable on 2x Retina, calculated). Script /tmp/sup-blood-desk/wheel/run3.sh.
- Repaint: restore, show and uncover now paint the current state with no input; dropped newest frame retried (3 max, only while visible). Hidden or minimised: no frames. Covered windows still draw.
- Idle visible 20 s: 0 frames, context switches 153 -> 148 (top, one run).
- Unmeasured: timing of the 07b2a01 binaries, live drag resize, 120 Hz.

## Idle CPU: on-demand workers dropped
- Decision by the coordinator's rule (small, or drop): the patch is 259 lines and restructures the window loop, for about 0.02% idle CPU. Idle CPU (0.036 vs gpui 0.014 %) is recorded as a cost of Blood.
- Patch kept at notes/blood-ondemand-workers.patch. It cut 20 s context switches 139 -> 16; quit with a write in flight and first request after idle passed; images while scrolling, cancelling, sign-in and updater were never checked. Do not apply it unchecked.

## Peak memory gap at launch (101.5 vs 85.4 MB, 07b2a01, demo, 1x)
- Forcing 2 drawables changes nothing; window layer trees match gpui except a hidden backing view.
- At the peak: graphics ledger 51.2 vs 41.3, internal 39.2 vs 35.8, purgeable 13.4 vs 11.4. IOSurface is equal (two 4.55 MB).
- Ablation: glyph atlas 1024 instead of the fixed 2048 (`ATLAS_SIZE`, private R8) takes Blood to 95.4 footprint, 47.0 graphics (median of 5; text is garbled in the ablation). gpui starts its atlases at 1024.
- Done in 6cee080: starts at 1024, doubles to 2048 when full, no eviction. 0 differing pixels vs 3f2ce03 at 1x and 2x (CJK+emoji, forced mid-frame growth, theme change). Growth frame CPU 7.58 vs 7.53 ms, GPU 1.70 vs 1.66 (median of 10). Headless peak MB, 2048 -> 1024 start: 1x launch 86.2 -> 80.2, 1x CJK 119.3 -> 112.3, 2x launch 115.3 -> 112.5, 2x CJK 149.5 -> 149.4. Not tested: atlas reset after growth (scale change, overflow).
- Metal's currentAllocatedSize is lower for Blood (15.5, 12.4 with the small atlas) than gpui (17.3), so the remaining ~5.7 MB of graphics is not Metal buffers or textures. Unexplained.
- Internal: malloc small +1.8, stacks +1.1. Purgeable +2: unexplained.
- Scripts: /tmp/sup-blood-desk/mem2/.

## Resize (6aa2610, 5d3b009)
- Drag loop: simulated (frame changes in the tracking run loop mode, no mouse): 60/60 sizes with a frame, one per size, in the resize transaction; build before 6aa2610 drew none and kept launch widths. Hidden window: no frames. Idle 20 s CPU unchanged (6.5 vs 6.4 ms). A real edge drag is unverified.
- The harness `resize` verb runs the normal loop, not the drag loop.
- 78ea9d1, main ms per drawn size p50/p95 (3 runs): conversation 5.7-5.8/7.3-7.4, preview 7.1-7.2/8.9-9.8 (p95 still over 8). Clock ~1.1 GHz in the sweep, so compare cycles (conv 6.1-6.4M, preview 7.7-8.0M p50).
- Wall, size set to drawable presented handler (2 runs, `/tmp/sup-blood-desk/nd/run.py`, 30 Hz): list and conversation p50 22-28 ms, p95 39-71, max 78-92; preview p50 13-24.
- Open: the main thread blocks in nextDrawable (0.2-1.0 s per sweep), so the 1.44 s sweep takes 1.6-2.1 s. Holding a size until nothing is in flight gained nothing; not committed.
- Unverified: keys typed during a real drag.

## State when the work stopped
- Last commit checked: f3ad6f8. Release pair and screenshot build succeed; glass check passes (launch and idle).
- Content gate on f3ad6f8: only launch, slash and cmdk count ("small"). The other 7 cases grade DIFFERENT CONTENT. open-1428, big5k-open and big50k-open show the gallery keycap `i` where the baseline binary shows `g` (changed in b9825c3 on purpose). The cases checked (open-1428, big5k and big50k scrolled or end) also have small tiles beyond 2 px that `bench/byeye.json` does not cover; the cause is not found.
- Not run on f3ad6f8: the 14 resize pixel checks, keys typed during a simulated drag, preview p95. Nothing was installed; `bin/blood` still holds 3f2ce03.
- Dropped experiment, no code kept: in `sup_mac_size_due`, also holding a new size while the gate's `inflight` was above 0. Drawable wait per sweep 771-795 ms before, 723-824 ms with it.
- The `resize` measurements drive the normal loop, not AppKit's drag loop. A real edge drag is unverified.
- Test harnesses lived in `/tmp/sup-blood-desk/` and are not in the repo.
