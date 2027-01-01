#!/usr/bin/env python3
"""Sup in GPUI, Blood and Coffee, measured the same way. See docs/coffee-vs-gpui.md.

  compare_desktop.py watch                         live table for a side pane
  compare_desktop.py show                          print the table once
  compare_desktop.py set METRIC SIDE VALUE [NOTE]  record a number measured elsewhere
  compare_desktop.py big SIDE=BINARY ...           the long diff left in $SUP_LIVE_CACHE by tests/live.rs
  compare_desktop.py size|idle|launch|probe SIDE=BINARY ...  measure and record (opens windows)
"""
import ctypes, json, os, shutil, statistics, subprocess, sys, tempfile, time

HERE = os.path.dirname(os.path.abspath(__file__))
STORE = os.path.join(HERE, "..", "coffee", "bench", "numbers.json")
SIDES = ("gpui", "blood", "coffee")
# key, label, unit, digits. Lower is better in every row.
ROWS = [
    ("BUILD", None, None, None),
    ("build_s", "clean release build", "s", 0),
    ("binary_mb", "binary", "MB", 1),
    ("LAUNCH", None, None, None),
    ("launch_ms", "start to first frame", "ms", 0),
    ("AT REST", None, None, None),
    ("idle_mb", "memory", "MB", 0),
    ("peak_mb", "peak memory", "MB", 0),
    ("idle_cpu", "CPU over 10 s", "%", 3),
    ("KEYS AND SCROLL (main-thread CPU per input)", None, None, None),
    ("key_ms", "list: j/k, median", "ms", 2),
    ("open_ms", "open a PR, CPU until settled", "ms", 0),
    ("conv_ms", "conversation scroll, median", "ms", 2),
    ("diff_ms", "diff scroll, median", "ms", 2),
    ("diff_p99", "diff scroll, p99", "ms", 2),
    ("diff_max", "diff scroll, worst", "ms", 2),
    ("A 12,600-ROW DIFF (sup#62)", None, None, None),
    ("big_open", "open Files, CPU until settled", "ms", 0),
    ("big_ms", "scroll 19,200 pt, average", "ms", 2),
    ("big_p99", "scroll, p99", "ms", 2),
    ("big_max", "scroll, worst", "ms", 2),
    ("big_mb", "memory after scrolling", "MB", 0),
]


def load():
    try:
        with open(STORE) as f:
            return json.load(f)
    except FileNotFoundError:
        return {"numbers": {}, "notes": {}}


def record(metric, side, value, note=None):
    assert metric in [r[0] for r in ROWS if r[1]], "unknown metric " + metric
    assert side in SIDES, "unknown side " + side
    j = load()
    j["numbers"].setdefault(metric, {})[side] = {"value": round(value, 4), "note": note or "", "at": time.strftime("%Y-%m-%d %H:%M")}
    os.makedirs(os.path.dirname(STORE), exist_ok=True)
    with open(STORE + ".tmp", "w") as f:
        json.dump(j, f, indent=1, sort_keys=True)
    os.replace(STORE + ".tmp", STORE)


def table(color=True):
    j = load()["numbers"]
    paint = (lambda c, s: "\033[%sm%s\033[0m" % (c, s)) if color else (lambda c, s: s)
    out = [paint("1", "Sup: GPUI vs Blood vs Coffee"), "", paint("2", "%-33s%12s%12s%12s" % ("lower is better", "GPUI", "Blood", "Coffee"))]
    notes = []
    for key, label, unit, digits in ROWS:
        if not label:
            out += ["", paint("1", key)]
            continue
        got = j.get(key, {})
        best = min((v["value"] for v in got.values()), default=None)
        line = " %-32s" % label
        for s in SIDES:
            v = got.get(s)
            if not v:
                line += paint("2", "%12s" % "—")
                continue
            mark = ""
            if v["note"]:
                if v["note"] not in notes:
                    notes.append(v["note"])
                mark = "¹²³⁴⁵⁶⁷⁸⁹"[notes.index(v["note"])] if len(notes) <= 9 else "*"
            text = "%12s" % ("%.*f %s%s" % (digits, v["value"], unit, mark))
            line += paint("34;1", text) if len(got) > 1 and v["value"] == best else text
        out.append(line)
    out += [""] + [paint("2", "%s %s" % ("¹²³⁴⁵⁶⁷⁸⁹"[i], n)) for i, n in enumerate(notes[:9])]
    last = max((v["at"] for g in j.values() for v in g.values()), default="never")
    return "\n".join(out + [paint("2", "last measured " + last)])


def watch():
    seen = None
    while True:
        text = table()
        if text != seen:
            sys.stdout.write("\033[?25l\033[H\033[2J" + text)
            sys.stdout.flush()
            seen = text
        time.sleep(2)


# ---------- measuring ----------

libc = ctypes.CDLL(None)


class Timebase(ctypes.Structure):
    _fields_ = [("numer", ctypes.c_uint32), ("denom", ctypes.c_uint32)]


tb = Timebase()
libc.mach_timebase_info(ctypes.byref(tb))


def rusage(pid):
    """(CPU seconds, footprint bytes, peak footprint bytes), the numbers Activity Monitor shows."""
    buf = (ctypes.c_uint64 * 64)()
    if libc.proc_pid_rusage(pid, 4, ctypes.byref(buf)) != 0:
        raise RuntimeError("the app is gone")
    v = buf[2:]
    return (v[0] + v[1]) * tb.numer / tb.denom / 1e9, v[7], v[28]


def clean_env(tmp, **extra):
    """No real token and no real settings can reach a measured app."""
    env = {k: v for k, v in os.environ.items() if not k.startswith(("SUP_", "XDG_", "GH_", "GITHUB_"))}
    env.update(XDG_CACHE_HOME=tmp + "/cache", XDG_CONFIG_HOME=tmp + "/config", GH_CONFIG_DIR=tmp + "/gh",
               GH_TOKEN="sup-bench-no-token", SUP_NO_UPDATE_CHECK="1", SUP_MATERIAL="opaque")
    env.update(extra)
    return env


def idle(side, path, reps=3):
    got = []
    for _ in range(reps):
        with tempfile.TemporaryDirectory() as tmp:
            p = subprocess.Popen([path, "--demo"], env=clean_env(tmp), stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)
            try:
                time.sleep(5)
                a = rusage(p.pid)
                time.sleep(10)
                b = rusage(p.pid)
                assert p.poll() is None, side + " exited while idle"
                got.append((b[1] / 2**20, b[2] / 2**20, (b[0] - a[0]) * 10))
            finally:
                p.kill()
                p.wait()
    for key, v in zip(("idle_mb", "peak_mb", "idle_cpu"), zip(*got)):
        print(side, key, ["%.3f" % x for x in v])
        record(key, side, statistics.median(v))


PROBE = "/tmp/sup-probe.dylib"


def probe_once(path, launch_only=False, shots=None, big=None):
    with tempfile.TemporaryDirectory() as tmp:
        out = tmp + "/out.json"
        env = clean_env(tmp, SUP_PROBE_OUT=out, DYLD_INSERT_LIBRARIES=PROBE)
        if launch_only:
            env["SUP_PROBE_LAUNCH"] = "1"
        args = ["--demo"]
        if big:
            assert not os.path.exists(big + "/sup/token"), "a real token is in the cache"
            shutil.copytree(big, tmp + "/cache")
            env["SUP_PROBE_BIG"] = "1"
            args = []
        if shots:
            os.makedirs(shots, exist_ok=True)
            env["SUP_PROBE_SHOTS"] = shots
        env["SUP_PROBE_START"] = str(time.clock_gettime_ns(time.CLOCK_UPTIME_RAW) / 1e6)
        p = subprocess.Popen([path] + args, env=env, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, start_new_session=True)
        try:
            _, err = p.communicate(timeout=45)
        except subprocess.TimeoutExpired:
            p.kill()
            _, err = p.communicate()
        if not os.path.exists(out):
            raise RuntimeError("no result from %s: %s" % (path, err.decode(errors="replace")[-500:]))
        with open(out) as f:
            return json.load(f)


def pct(v, q):
    v = sorted(v)
    return v[min(len(v) - 1, int(len(v) * q / 100))]


def build_probe():
    src = os.path.join(HERE, "probe.m")
    subprocess.run(["clang", "-dynamiclib", "-fobjc-arc", "-O2", "-Wno-deprecated-declarations", "-framework", "AppKit",
                    "-framework", "Metal", src, "-o", PROBE], check=True)


def launch(sides, n=15):
    """Rounds alternate between the apps, so a slow moment on the Mac hits all of them."""
    build_probe()
    got = {s: [] for s, _ in sides}
    for _ in range(n):
        for s, path in sides:
            got[s].append(probe_once(path, launch_only=True)["launch"])
    for s, v in got.items():
        print(s, "launch", sorted(round(x) for x in v))
        record("launch_ms", s, statistics.median(v))


def probe(sides, reps=2):
    build_probe()
    runs = {s: [] for s, _ in sides}
    for _ in range(reps):
        for s, path in sides:
            runs[s].append(probe_once(path))
    for s, got in runs.items():
        for k in ("list", "open", "conv", "diff"):
            cpu = [round(g[k].get("cpu") or statistics.median(g[k]["per_input"]), 2) for g in got]
            print(s, "%-5s" % k, "frames", [g[k]["frames"] for g in got], "cpu ms", cpu)
        moved = all(g[k]["frames"] >= len(g[k]["per_input"]) * 0.9 for g in got for k in ("list", "conv", "diff"))
        assert moved and all(g["key"] for g in got), s + ": some input drew no frame, so nothing was recorded"
        per = {k: [x for g in got for x in g[k]["per_input"]] for k in ("list", "conv", "diff")}
        record("key_ms", s, statistics.median(per["list"]))
        record("open_ms", s, statistics.median(g["open"]["cpu"] for g in got))
        record("conv_ms", s, statistics.median(per["conv"]))
        record("diff_ms", s, statistics.median(per["diff"]))
        record("diff_p99", s, pct(per["diff"], 99))
        record("diff_max", s, statistics.median(max(g["diff"]["per_input"]) for g in got))


def big(sides, reps=3):
    build_probe()
    runs = {s: [] for s, _ in sides}
    for _ in range(reps):
        for s, path in sides:
            runs[s].append(probe_once(path, big=os.environ["SUP_LIVE_CACHE"], shots="/tmp/sup-big/" + s))
    for s, got in runs.items():
        per = [x for g in got for x in g["diff"]["per_input"]]
        print(s, "key", [g["key"] for g in got], "frames", [g["diff"]["frames"] for g in got], "open", [round(g["files"]["cpu"], 1) for g in got],
              "average", [round(statistics.mean(g["diff"]["per_input"]), 2) for g in got], "mb", [round(g["mb"]) for g in got])
        assert all(g["diff"]["frames"] >= 150 for g in got), s + ": it did not scroll, so nothing was recorded"
        record("big_open", s, statistics.median(g["files"]["cpu"] for g in got))
        record("big_ms", s, statistics.mean(per))
        record("big_p99", s, pct(per, 99))
        record("big_max", s, statistics.median(max(g["diff"]["per_input"]) for g in got))
        record("big_mb", s, statistics.median(g["mb"] for g in got))


def main():
    cmd, args = (sys.argv[1:2] or ["show"])[0], sys.argv[2:]
    if cmd == "watch":
        watch()
    elif cmd == "show":
        print(table(sys.stdout.isatty()))
    elif cmd == "set":
        record(args[0], args[1], float(args[2]), " ".join(args[3:]))
    elif cmd in ("size", "idle"):
        for side, path in (a.split("=", 1) for a in args):
            if cmd == "size":
                record("binary_mb", side, os.path.getsize(path) / 1e6)
            else:
                idle(side, path)
    elif cmd in ("launch", "probe", "big"):
        {"launch": launch, "probe": probe, "big": big}[cmd]([a.split("=", 1) for a in args])
    else:
        sys.exit(__doc__)


if __name__ == "__main__":
    main()
