pkg/ui and its subpackages from Blood v0.0.19 (2d107f13), without test files. package.blood paths
and sources are rewritten for `desktop/wire_vendor.sh`.

- mac/shaders.metal.inc: rect and glass pixels far from every edge return a per-instance color before
  any buffer read (GPU execution 1.55 -> 0.79 ms a frame on an M-series Mac, liquid glass; pixels
  within 1/255). mac/shaders.metallib and shaders_metallib.inc rebuilt with build-metallib.sh.
