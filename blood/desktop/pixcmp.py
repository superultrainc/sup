#!/usr/bin/env python3
"""Pixel comparison of the Blood app against the GPUI baseline in the same demo state.

pixcmp.py [--themes a,b,c] [--only name,name] [--no-baseline]
Prints the share of pixels whose largest channel differs by more than THRESHOLD, and writes
base/blood/heat PNGs under results/desktop/pixcmp/<theme>/. Runs one app at a time, without a token.
"""
import json, os, struct, subprocess, sys, tempfile, zlib

RACE = "/Users/cardinal/Development/sup-race"
BASE_BIN = os.environ.get("SUP_BASE_BIN", RACE + "/target-blood-ref/release/sup-gpui")
BLOOD_BIN = os.environ.get("SUP_BLOOD_BIN", "/tmp/sup-blood-b/sup-blood-desktop")
# The baseline build that can run a script and save its own render.
SHOT_BASE = os.environ.get("SUP_SHOT_BASE", RACE + "/bench/bin/shot/sup-gpui-baseline")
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

# Text the demo data does not have: both accent forms, CJK, emoji with modifiers and joiners, right to left.
HARD = ["precomposed: caf\u00e9 r\u00e9sum\u00e9 \u00dcber", "combining: cafe\u0301 re\u0301sume\u0301 U\u0308ber",
        "cjk: \u6771\u4eac\u306e\u30b3\u30fc\u30c9\u30ec\u30d3\u30e5\u30fc \ud55c\uad6d\uc5b4",
        "emoji: \U0001F680 \U0001F44D\U0001F3FD \U0001F468\u200d\U0001F469\u200d\U0001F467 \U0001F1EF\U0001F1F5 \u26a0\ufe0f \U0001F389",
        "rtl: \u05e9\u05dc\u05d5\u05dd \u05e2\u05d5\u05dc\u05dd \u0645\u0631\u062d\u0628\u0627 end"]

# Big-PR states: name, script rows run before the picture, data file ("hard" is built here).
BIG = []
for pr, scrolls in (("9001", (0, 600, 2400)), ("9002", (0, 600))):
    for at in scrolls:
        rows = ["wait_idle", "open_pr " + pr] + (["scroll %d 1" % at] if at else [])
        BIG.append(("big%s-conv-%d" % (pr, at), rows, "noimg"))
    for at in scrolls:
        rows = ["wait_idle", "open_pr " + pr, "key tab"] + (["scroll %d 1" % at] if at else [])
        BIG.append(("big%s-split-%d" % (pr, at), rows, "noimg"))
        BIG.append(("big%s-unified-%d" % (pr, at), rows[:3] + ["key s", "key s"] + rows[3:], "noimg"))
BIG += [("hard-conv", ["wait_idle", "open_pr 9001"], "hard"),
        ("hard-split", ["wait_idle", "open_pr 9001", "key tab"], "hard"),
        ("hard-unified", ["wait_idle", "open_pr 9001", "key tab", "key s", "key s"], "hard")]

def hard_data(path):
    with open(RACE + "/bench/fixtures/demo_big_noimg.json") as f:
        d = json.load(f)
    p = next(p for p in d["prs"] if p["pr"]["number"] == 9001)
    p["detail"]["body"] = "\n\n".join(HARD) + "\n\n> " + "\n> ".join(HARD) + "\n\n| kind | text |\n| :--- | :---: |\n" + "\n".join(
        "| **%s** | `%s` |" % tuple(l.split(": ", 1)) for l in HARD) + "\n\n*italic* and [a link](demo:x) and <br> done"
    head = "diff --git a/src/hard.rs b/src/hard.rs\nindex 1..2 100644\n--- a/src/hard.rs\n+++ b/src/hard.rs\n@@ -1,6 +1,11 @@\n"
    body = "".join("+// %s\n" % l for l in HARD) + "".join(' let s%d = "%s"; // trailing\n' % (i, l) for i, l in enumerate(HARD))
    body += "+let long = \"" + (HARD[2] + " " + HARD[3] + " ") * 3 + "\";\n-old\n"
    body = body.replace("\n let", "\n let", 1)
    p["patch"] = head + body + p["patch"][p["patch"].index("diff --git", 10):]
    with open(path, "w") as f:
        json.dump(d, f)

def scripted(binary, rows, data, theme, png, tmp):
    """One scripted run that saves the app's own render after the last row."""
    path = RACE + "/bench/fixtures/demo_big_noimg.json" if data == "noimg" else tmp + "/hard.json"
    if data == "hard" and not os.path.exists(path):
        hard_data(path)
    script = tmp + "/script.txt"
    with open(script, "w") as f:
        f.write("\n".join(rows + ["wait_idle", "quit"]) + "\n")
    return run(binary, {"SUP_BENCH": script, "SUP_BENCH_OUT": tmp + "/out.json", "SUP_BENCH_DATA": path,
                        "SUP_MATERIAL": "opaque", "SUP_BENCH_SHOT": png}, theme, png, screenshot=False)

def run(binary, extra, theme, png, screenshot=True):
    with tempfile.TemporaryDirectory() as d:
        os.mkdir(d + "/gh")
        env = dict(os.environ, GH_TOKEN="sup-bench-no-token", GITHUB_TOKEN="sup-bench-no-token",
                   GH_CONFIG_DIR=d + "/gh", XDG_CACHE_HOME=d, XDG_CONFIG_HOME=d,
                   SUP_THEME=theme, SUP_NO_UPDATE_CHECK="1", **extra)
        if screenshot:
            env.update(SUP_SCALE="1", SUP_SCREENSHOT=png)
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

def report(theme, name, r):
    print(f"{theme:14} {name:20} " + ("size differs" if r is None else f"{r[0]:6.2f}% mean {r[1]:5.2f}"), flush=True)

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
            report(theme, name, compare(a, b, f"{d}/{name}-heat.png"))
        for name, rows, data in BIG:
            if only and not any(name.startswith(o) for o in only.split(",")):
                continue
            a, b = f"{d}/{name}-base.png", f"{d}/{name}-blood.png"
            with tempfile.TemporaryDirectory() as tmp:
                if "--no-baseline" not in args or not os.path.exists(a):
                    if not scripted(SHOT_BASE, rows, data, theme, a, tmp):
                        print(theme, name, "baseline failed"); continue
                if not scripted(BLOOD_BIN, rows, data, theme, b, tmp):
                    print(theme, name, "blood failed"); continue
            report(theme, name, compare(a, b, f"{d}/{name}-heat.png"))

if __name__ == "__main__":
    main()
