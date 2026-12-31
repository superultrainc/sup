#!/usr/bin/env python3
"""Sup in GPUI, Blood and Coffee, measured the same way. See docs/coffee-vs-gpui.md.

  compare_desktop.py watch                         live table for a side pane
  compare_desktop.py show                          print the table once
  compare_desktop.py set METRIC SIDE VALUE [NOTE]  record a number measured elsewhere
  compare_desktop.py size|idle SIDE=BINARY ...     measure and record
"""
import ctypes, json, os, statistics, subprocess, sys, tempfile, time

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
    ("KEYS AND SCROLL (main thread per frame)", None, None, None),
    ("key_ms", "list: j/k, median", "ms", 2),
    ("open_ms", "open a PR, until settled", "ms", 0),
    ("conv_ms", "conversation scroll, median", "ms", 2),
    ("diff_ms", "diff scroll, median", "ms", 2),
    ("diff_p99", "diff scroll, p99", "ms", 2),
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
    else:
        sys.exit(__doc__)


if __name__ == "__main__":
    main()
