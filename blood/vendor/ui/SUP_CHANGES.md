# pkg/ui, patched

Base: `pkg/ui` and its subpackages from Blood v0.0.19 (commit 2d107f13,
https://github.com/anomalyco/blood.git), MIT, see `LICENSE`. The untouched copy is commit 18bfb8c:
test files are left out, and `package.blood` paths and sources are rewritten so that
`desktop/wire_vendor.sh` can build against it. Every change after it:

| Commit | File | Change and why |
|---|---|---|
| bcf411d | `mac/shaders.metal.inc` | Rect and glass pixels far from every edge return a per-instance color before any buffer read. GPU execution 1.55 -> 0.79 ms a frame with glass, pixels within 1/255. `shaders.metallib` and `shaders_metallib.inc` rebuilt with `build-metallib.sh`. |
| 5ecad97 | `mac/metal_mac.m` | Color emoji: single-line runs skip color-font glyphs in the R8 pass and draw them from the BGRA icon atlas, up to 40 px. Wrapped runs do the same since the emoji advance commit. |

| a8fa52b, d4a7634 | `mac/metal_mac.m` | `SUP_BENCH_TEXT=<file>` writes the last frame's text rows (bench content check; unset in every measured run). |

- `mac/metal_mac.m`, `mac/shell_mac.m`, `mac/sup_gate.h`, `app/runner.blood`: the runner leaves a
  window's scene unbuilt while two drawables are queued, and keeps handling input. It used to build
  and then sit in `nextDrawable`, so a fast scroll ended on stale frames. The question goes through
  `blood_ui_gpu_fence` with ticket `UINT64_MAX`, to leave the host service's shape alone. A scene
  held 100 ms with nothing presented is built anyway. 30 Hz, 20 bursts: last wheel input to screen
  115 -> 91 ms, input delivered late 21 -> 1 ms. Holding at one queued frame halved the frame rate;
  a third drawable measured no better. 120 Hz is untested: the bench build takes
  `SUP_GATE_DRAWABLES=3` to compare.
- `mac/shell_mac.m`, `mac/metal_mac.m`, `app/runner.blood`: a window redraws when it comes back into
  sight (restore, show, uncover), and a newest frame that Core Animation drops while the window is
  visible is redrawn, at most 3 times in a row. Before, it kept old content until the next input.
  Hidden or minimised it now builds no scene; state changes wait for the window to be seen.
- Images composite in sRGB space in `image_fs` (framebuffer fetch, no fixed-function blending), as browsers do.
- `mac/metal_mac.m`: a face spec `plain:name` keeps the system face but gives it the plain Apple fallback list, for gpui's emoji and CJK advances.
- `mac/metal_mac.m`: `ui_metal_warm_face` shapes a sample with a face's cached font from any thread, so
  an app can load fallback fonts before the main thread needs them.
- `mac/metal_mac.m`: the glyph atlas starts at 1024 and doubles to 2048 when full (old texels copied on the
  GPU, glyphs keep their positions, no eviction), instead of a fixed 2048.

- `view.blood` `View.cursor` + `ui.cursor_at`, `app/runner.blood` `Runner.sync_cursors`: pointer and
  text cursors over controls (a node with a click message gets the pointing hand).

- `mac/shell_mac.m`, `app/runner.blood`: live redraw while AppKit holds the main thread (edge drag,
  menu and title-bar tracking). The app pumps with `sup_mac_pump`, passing a C callback that runs one
  turn; `setFrameSize` calls it inside the resize's transaction, a tracking-mode timer between sizes.
  `Runner.sup_wait_ms`, `sup_mac_window_size` and `sup_mac_built` support the loop and the resize bench.
- `mac/shell_mac.m`: at most one new window size is drawn per display refresh (`sup_mac_size_due`, asked
  by the app before it lays out; a wake draws the last size). Sizes AppKit applies inside its own loops
  are always drawn, in the resize transaction.
