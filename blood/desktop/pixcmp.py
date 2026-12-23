#!/usr/bin/env python3
"""Pixel comparison of the Blood app against the GPUI baseline in the same demo state.

pixcmp.py [--themes a,b,c] [--only name,name] [--no-baseline]
Prints the share of pixels whose largest channel differs by more than THRESHOLD, and writes
base/blood/heat PNGs under results/desktop/pixcmp/<theme>/. Runs one app at a time, without a token.
"""
import os, struct, subprocess, sys, tempfile, zlib

RACE = "/Users/cardinal/Development/sup-race"
BASE_BIN = os.environ.get("SUP_BASE_BIN", RACE + "/target-blood-ref/release/sup-gpui")
BLOOD_BIN = os.environ.get("SUP_BLOOD_BIN", "/tmp/sup-blood-b/sup-blood-desktop")
OUT = RACE + "/results/desktop/pixcmp"
THRESHOLD = 16

def palette(words):
    return "cmd-k " + " ".join("space" if c == " " else c for c in words) + " enter"

PR = {"SUP_OPEN_PR": "1428"}
# name, baseline env, Blood env
STATES = [
    ("list", {}, {}),
    ("preview", {"SUP_PREVIEW": "1"}, {"SUP_KEYS": "space"}),
    ("pr", PR, PR),
    ("files", dict(PR, SUP_OPEN_TAB="files"), dict(PR, SUP_OPEN_TAB="files")),
    ("commits", dict(PR, SUP_OPEN_TAB="commits"), dict(PR, SUP_OPEN_TAB="commits")),
    ("checks", dict(PR, SUP_OPEN_TAB="checks"), dict(PR, SUP_OPEN_TAB="checks")),
    ("palette", {"SUP_OPEN_MODAL": "palette"}, {"SUP_KEYS": "cmd-k"}),
    ("theme", {"SUP_OPEN_MODAL": "theme"}, {"SUP_KEYS": "t"}),
    ("merge", {"SUP_OPEN_MODAL": "merge"}, {"SUP_KEYS": "m"}),
    ("comment", {"SUP_OPEN_MODAL": "comment"}, {"SUP_KEYS": "M"}),
    ("picker", dict(PR, SUP_OPEN_MODAL="picker"), dict(PR, SUP_KEYS="r")),
    ("feedback", {"SUP_OPEN_MODAL": "feedback"}, {"SUP_KEYS": palette("feedback")}),
    ("font", {"SUP_OPEN_MODAL": "font"}, {"SUP_KEYS": palette("code font")}),
    ("extension", {"SUP_OPEN_MODAL": "extension"}, {"SUP_KEYS": palette("extension")}),
    ("update", {"SUP_OPEN_MODAL": "update"}, {"SUP_KEYS": palette("update")}),
]

def run(binary, extra, theme, png):
    with tempfile.TemporaryDirectory() as d:
        os.mkdir(d + "/gh")
        env = dict(os.environ, GH_TOKEN="sup-bench-no-token", GITHUB_TOKEN="sup-bench-no-token",
                   GH_CONFIG_DIR=d + "/gh", XDG_CACHE_HOME=d, XDG_CONFIG_HOME=d,
                   SUP_THEME=theme, SUP_SCALE="1", SUP_SCREENSHOT=png, SUP_NO_UPDATE_CHECK="1", **extra)
        if os.path.exists(png):
            os.remove(png)
        subprocess.run([binary, "--demo"], env=env, capture_output=True, timeout=60)
    return os.path.exists(png)

def pixels(png):
    """Top-down BGRA/BGR rows via sips, which is far faster than inflating PNG in Python."""
    with tempfile.TemporaryDirectory() as d:
        bmp = d + "/a.bmp"
        subprocess.run(["sips", "-s", "format", "bmp", png, "--out", bmp], check=True, capture_output=True)
        b = open(bmp, "rb").read()
    start, = struct.unpack_from("<I", b, 10)
    w, h = struct.unpack_from("<ii", b, 18)
    bpp = struct.unpack_from("<H", b, 28)[0] // 8
    stride = (w * bpp + 3) & ~3
    rows = [b[start + y * stride: start + y * stride + w * bpp] for y in range(abs(h))]
    if h > 0:
        rows.reverse()
    return w, abs(h), bpp, rows

def write_png(path, w, h, rows):
    def chunk(t, d):
        return struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d))
    data = b"".join(b"\0" + bytes(r) for r in rows)
    open(path, "wb").write(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0))
                           + chunk(b"IDAT", zlib.compress(data, 3)) + chunk(b"IEND", b""))

def compare(a_png, b_png, heat_png):
    w, h, abpp, a = pixels(a_png)
    bw, bh, bbpp, b = pixels(b_png)
    if (w, h) != (bw, bh):
        return None
    count, total, heat = 0, 0, []
    for ra, rb in zip(a, b):
        out = bytearray(w * 3)
        for x in range(w):
            i, j = x * abpp, x * bbpp
            d0 = abs(ra[i] - rb[j]); d1 = abs(ra[i + 1] - rb[j + 1]); d2 = abs(ra[i + 2] - rb[j + 2])
            total += d0 + d1 + d2
            if d0 > THRESHOLD or d1 > THRESHOLD or d2 > THRESHOLD:
                count += 1
                out[x * 3] = 255
            else:
                g = (ra[i] + ra[i + 1] + ra[i + 2]) // 9 + 20
                out[x * 3] = out[x * 3 + 1] = out[x * 3 + 2] = g
        heat.append(out)
    write_png(heat_png, w, h, heat)
    return 100.0 * count / (w * h), total / (w * h * 3)

def main():
    args = sys.argv[1:]
    opt = lambda k, d: args[args.index(k) + 1] if k in args else d
    themes = opt("--themes", "cinder-peak,merino-light,midnight-tundra").split(",")
    only = opt("--only", "")
    for theme in themes:
        d = f"{OUT}/{theme}"
        os.makedirs(d, exist_ok=True)
        for name, base_env, blood_env in STATES:
            if only and name not in only.split(","):
                continue
            a, b = f"{d}/{name}-base.png", f"{d}/{name}-blood.png"
            if "--no-baseline" not in args or not os.path.exists(a):
                if not run(BASE_BIN, base_env, theme, a):
                    print(theme, name, "baseline failed"); continue
            if not run(BLOOD_BIN, blood_env, theme, b):
                print(theme, name, "blood failed"); continue
            r = compare(a, b, f"{d}/{name}-heat.png")
            print(f"{theme:14} {name:10} " + ("size differs" if r is None else f"{r[0]:6.2f}% mean {r[1]:5.2f}"), flush=True)

if __name__ == "__main__":
    main()
