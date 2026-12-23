# pkg/ui, patched

Base: `pkg/ui` and its subpackages from Blood v0.0.19 (commit 2d107f13,
https://github.com/anomalyco/blood.git), MIT, see `LICENSE`. The untouched copy is commit 18bfb8c:
test files are left out, and `package.blood` paths and sources are rewritten so that
`desktop/wire_vendor.sh` can build against it. Every change after it:

| Commit | File | Change and why |
|---|---|---|
| bcf411d | `mac/shaders.metal.inc` | Rect and glass pixels far from every edge return a per-instance color before any buffer read. GPU execution 1.55 -> 0.79 ms a frame with glass, pixels within 1/255. `shaders.metallib` and `shaders_metallib.inc` rebuilt with `build-metallib.sh`. |
| 5ecad97 | `mac/metal_mac.m` | Color emoji: single-line runs skip color-font glyphs in the R8 pass and draw them from the BGRA icon atlas, up to 40 px. Wrapped runs do the same since the emoji advance commit. |
| (next) | `mac/metal_mac.m` | A face spec `path#PostScriptName` loads that instance of a font file, so the code font falls back to the same emoji and CJK fonts as gpui; wrapped runs draw emoji in color. |
| a8fa52b, d4a7634 | `mac/metal_mac.m` | `SUP_BENCH_TEXT=<file>` writes the last frame's text rows (bench content check; unset in every measured run). |

- Images composite in sRGB space in `image_fs` (framebuffer fetch, no fixed-function blending), as browsers do.
