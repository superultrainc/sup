#!/usr/bin/env python3
"""Run a TUI in a pty, drive it with a script, and dump cell grids; diff two binaries.

usage: cellshot.py diff BIN_A BIN_B [--size 120x40] [--scenario NAME] [-v]
       cellshot.py dump BIN [--size 120x40] [--scenario NAME]
"""
import fcntl, os, pty, select, shutil, signal, struct, sys, tempfile, termios, time, unicodedata

DOWN, UP, LEFT, RIGHT, ENTER, ESC, TAB = "\x1b[B", "\x1b[A", "\x1b[D", "\x1b[C", "\r", "\x1b", "\t"

CLICK, WD, WU = "\x1b[<0;%d;%dM", "\x1b[<65;%d;%dM", "\x1b[<64;%d;%dM"

# Each step is (label, bytes). A snapshot is taken after every step.
SCENARIOS = {
    "list": [("start", ""), ("down", "j"), ("down3", "jjj"), ("end", "G"), ("top", "g"), ("up", "k")],
    "filter": [("slash", "/"), ("typed", "fix"), ("enter", ENTER), ("down", "j"), ("esc", ESC),
               ("none", "/zzzzqq"), ("noneesc", ESC), ("status", "s"), ("status2", "s"), ("statusb", "S"), ("esc2", ESC),
               ("repo", "p"), ("repo2", "p"), ("repoprev", "P"), ("esc3", ESC), ("mine", "a"), ("mineoff", "a"), ("rev", "r"), ("esc4", ESC),
               ("hash", "/#audio"), ("escx", ESC), ("at", "/@dwalsh"), ("escy", ESC), ("word", "/approved"), ("bs", "\x7f"), ("escz", ESC)],
    "sort": [("pal", "\x0b"), ("typed", "sort by title"), ("enter", ENTER), ("down", "jj"), ("pal2", "\x0b"), ("size", "sort by size"), ("enter2", ENTER),
             ("pal3", "\x0b"), ("again", "sort by size"), ("enter3", ENTER), ("pal4", "\x0b"), ("status", "sort by status"), ("enter4", ENTER)],
    "help": [("help", "?"), ("scroll", "jjj"), ("close", ESC)],
    "preview": [("on", " "), ("down", "j"), ("pgdn", "\x04"), ("pgup", "\x15"), ("down2", "jj"), ("off", " ")],
    "detail": [("open", ENTER), ("j", "j"), ("jj", "jjjjjjjj"), ("pgdn", "\x04"), ("end", "G"), ("top", "g"),
               ("tab2", "2"), ("d1", "jjjj"), ("dn", "n"), ("dn2", "n"), ("dp", "p"), ("split", "s"), ("sj", "jjj"),
               ("tab3", "3"), ("tab4", "4"), ("tab1", "1"), ("back", ESC)],
    "palette": [("open", "\x0b"), ("typed", "so"), ("down", DOWN), ("esc", ESC)],
    "actions": [("approve", "A"), ("aesc", ESC), ("close", "X"), ("xesc", ESC), ("draft", "W"), ("wy", "y"), ("draft2", "W"), ("wy2", "y"),
                ("approve2", "A"), ("ay", "y"), ("down", "j"), ("close2", "X"), ("xy", "y")],
    "merge": [("merge", "m"), ("mj", "j"), ("mk", "k"), ("branch", "b"), ("auto", "a"), ("auto2", "a"), ("admin", "!"), ("mesc", ESC),
              ("down", "jj"), ("merge2", "m"), ("my", "y"), ("down2", "jjj"), ("merge3", "m"), ("m3a", "a"), ("m3y", ENTER)],
    "comment": [("open", "M"), ("typed", "hello world"), ("nl", "\r"), ("at", "see @a"), ("down", DOWN), ("tab", "\t"), ("left", "\x1b[D\x1b[D"),
                ("up", "\x1b[A"), ("word", "\x17"), ("cesc", ESC), ("reopen", "M"), ("send", "\x13"), ("req", "D"), ("reqt", "please fix"), ("reqsend", "\x13")],
    "detailactions": [("open", ENTER), ("approve", "A"), ("ay", "y"), ("merge", "m"), ("my", "y"), ("back", ESC)],
    "picker": [("open", ENTER), ("rev", "r"), ("down", DOWN), ("toggle", " "), ("typed", "a"), ("sp", " "), ("bs", "\x7f"), ("esc", ESC),
               ("rev2", "r"), ("enter", ENTER), ("rev3", "r"), ("t3", " "), ("d3", DOWN), ("t4", " "), ("e3", ENTER), ("back", ESC)],
    # Rows and columns are the 130x44 layout's; at other sizes they still hit the same on both.
    "mouse": [("wd", WD % (6, 9)), ("wd2", WD % (6, 9)), ("wd3", WD % (100, 30)), ("wu", WU % (6, 9)), ("row", CLICK % (6, 8)), ("row2", CLICK % (20, 12)),
              ("rowx", CLICK % (100, 16)), ("head", CLICK % (30, 3)), ("foot", CLICK % (30, 44)), ("release", "\x1b[<0;6;10m"), ("right", "\x1b[<2;6;10M"),
              ("drag", "\x1b[<32;6;14M"), ("again", CLICK % (20, 12)), ("twice", CLICK % (20, 12)), ("back", ESC),
              ("pre", " "), ("pwheel", WD % (90, 20)), ("pwheel2", WD % (90, 20)), ("pup", WU % (90, 20)), ("lwheel", WD % (10, 20)),
              ("lrow", CLICK % (10, 9)), ("ptab2", CLICK % (72, 4)), ("ptab4", CLICK % (110, 4)), ("ptab1", CLICK % (58, 4)), ("plink", CLICK % (80, 12)), ("preoff", " "),
              ("open", ENTER), ("cwheel", WD % (40, 20)), ("cwheel2", WD % (40, 20)), ("cup", WU % (40, 20)), ("link", CLICK % (30, 9)), ("side", CLICK % (110, 7)),
              ("files", CLICK % (25, 3)), ("dwheel", WD % (80, 25)), ("dwheel2", WD % (80, 25)), ("dwheel3", WD % (80, 25)), ("dup", WU % (80, 25)),
              ("tree", CLICK % (10, 8)), ("tree2", CLICK % (10, 9)), ("split", "s"), ("swheel", WD % (90, 25)), ("tree3", CLICK % (8, 7)),
              ("commits", CLICK % (44, 3)), ("kwheel", WD % (40, 20)), ("checks", CLICK % (57, 3)), ("conv", CLICK % (5, 3)), ("gap", CLICK % (17, 3)),
              ("modal", "A"), ("mwheel", WD % (60, 20)), ("mclick", CLICK % (25, 3)), ("mesc", ESC), ("back2", ESC),
              ("help", "?"), ("hwheel", WD % (60, 20)), ("hwheel2", WU % (60, 20)), ("hclick", CLICK % (2, 2))],
    "feedback": [("pal", "\x0b"), ("q", "feedback"), ("open", ENTER), ("empty", "\x13"), ("typed", "it works"), ("tab", "\t"), ("d1", "first line"), ("nl", "\r"), ("d2", "second"),
                 ("shtab", "\x1b[Z"), ("shtab2", "\x1b[Z"), ("right", "\x1b[C"), ("left", "\x1b[D\x1b[D"), ("esc", ESC), ("pal2", "\x0b"), ("q2", "feedback"), ("reopen", ENTER), ("send", "\x13")],
    "update": [("pal", "\x0b"), ("q", "updates"), ("open", ENTER), ("install", ENTER), ("pal2", "\x0b"), ("q2", "updates"), ("open2", ENTER), ("skip", "s"),
               ("pal3", "\x0b"), ("q3", "star super"), ("star", ENTER), ("pal4", "\x0b"), ("q4", "starred"), ("star2", ENTER)],
    "gallery": [("open", ENTER), ("g", "i"), ("next", "l"), ("next2", "l"), ("prev", "h"), ("o", "o"), ("esc", ESC), ("g2", "i"), ("q", "q"),
                ("files", "2"), ("end", "G"), ("up", "\x15"), ("back", ESC), ("down", "j"), ("open2", ENTER), ("g3", "i"), ("next3", "j"), ("close", "i"), ("end2", "G")],
    "resize": [("open", ENTER), ("narrow", (100, 30)), ("wide", (170, 50)), ("files", "2"), ("split", (200, 50)), ("tiny", (60, 16)), ("back", ESC), ("list", (130, 44)), ("pre", " "), ("pre2", (110, 30)), ("pre3", (90, 30)), ("gal", ENTER), ("gi", "i"), ("gsize", (120, 40))],
    "copy": [("c", "c"), ("open", ENTER), ("c2", "c"), ("o", "o")],
    "workflows": [("open", "/#1403"), ("sel", ENTER), ("pr", ENTER), ("pal", "\x0b"), ("q", "workflows"), ("confirm", ENTER), ("y", "y"), ("copy", "\x0b"), ("back", ESC), ("back2", ESC)],
}


class Screen:
    def __init__(self, w, h):
        self.w, self.h = w, h
        self.clear()
        self.x = self.y = 0
        self.wrap = False
        self.pen = ("d", "d", "")
        self.buf = b""
        self.replies = b""
        self.apc = 0
        self.modes = set()

    def blank(self):
        return (" ", ("d", self.pen[1] if hasattr(self, "pen") else "d", ""))

    def clear(self):
        self.g = [[(" ", ("d", "d", ""))] * self.w for _ in range(self.h)]

    def feed(self, data):
        self.buf += data
        b = self.buf
        i = 0
        n = len(b)
        while i < n:
            c = b[i]
            if c == 0x1B:
                if i + 1 >= n:
                    break
                k = b[i + 1]
                if k == ord("["):
                    j = i + 2
                    while j < n and not 0x40 <= b[j] <= 0x7E:
                        j += 1
                    if j >= n:
                        break
                    self.csi(b[i + 2:j].decode("latin1"), chr(b[j]))
                    i = j + 1
                elif k in b"]P_^X":
                    j = i + 2
                    while j < n and b[j] != 7 and not (b[j] == 0x1B and j + 1 < n and b[j + 1] == 92):
                        j += 1
                    if j >= n:
                        break
                    body = b[i + 2:j]
                    if k == ord("]") and body.startswith(b"11;?"):
                        self.replies += b"\x1b]11;rgb:0d0d/1111/1717\x1b\\"
                    if k == ord("_"):
                        self.apc += 1
                        if body.startswith(b"Gi=31"):
                            self.replies += b"\x1b_Gi=31;OK\x1b\\" if self.kitty else b""
                    i = j + (1 if b[j] == 7 else 2)
                else:
                    i += 2
                continue
            if c < 0x20 or c == 0x7F:
                if c == 13:
                    self.x, self.wrap = 0, False
                elif c == 10:
                    self.y = min(self.y + 1, self.h - 1)
                i += 1
                continue
            j = i
            while j < n and b[j] >= 0x20 and b[j] != 0x7F:
                j += 1
            chunk = b[i:j]
            try:
                text = chunk.decode("utf-8")
            except UnicodeDecodeError as e:
                if j >= n and e.start > len(chunk) - 4:
                    text = chunk[:e.start].decode("utf-8")
                    j = i + e.start
                    self.put_text(text)
                    i = j
                    break
                text = chunk.decode("utf-8", "replace")
            self.put_text(text)
            i = j
        self.buf = b[i:]

    def put_text(self, text):
        clusters = []
        for ch in text:
            o = ord(ch)
            joins = clusters and (
                unicodedata.category(ch) in ("Mn", "Me", "Cf") or 0x1F3FB <= o <= 0x1F3FF or 0xFE00 <= o <= 0xFE0F
                or clusters[-1].endswith("\u200d")
                or (0x1F1E6 <= o <= 0x1F1FF and len(clusters[-1]) == 1 and 0x1F1E6 <= ord(clusters[-1]) <= 0x1F1FF)
            )
            if joins:
                clusters[-1] += ch
            else:
                clusters.append(ch)
        for cl in clusters:
            o = ord(cl[0])
            wide = unicodedata.east_asian_width(cl[0]) in "WF" or "\ufe0f" in cl or 0x1F1E6 <= o <= 0x1F1FF
            cw = 2 if wide else 1
            if unicodedata.category(cl[0]) in ("Mn", "Me", "Cf"):
                # A read can split a kitty placeholder from its row and column marks.
                x = self.x if self.wrap else self.x - 1
                if x >= 0 and self.g[self.y][x][0].startswith("\U0010eeee"):
                    self.g[self.y][x] = (self.g[self.y][x][0] + cl, self.g[self.y][x][1])
                continue
            if self.wrap or self.x + cw > self.w:
                self.x, self.wrap = 0, False
                self.y = min(self.y + 1, self.h - 1)
            self.g[self.y][self.x] = (cl, self.pen)
            if cw == 2 and self.x + 1 < self.w:
                self.g[self.y][self.x + 1] = ("", self.pen)
            self.x += cw
            if self.x >= self.w:
                self.x, self.wrap = self.w - 1, True

    def csi(self, p, f):
        if p.startswith("?") and f in "hl":
            for m in p[1:].split(";"):
                self.modes.add(m) if f == "h" else self.modes.discard(m)
        if p.startswith("?") or p.startswith(">") or p.startswith("<") or p.startswith("="):
            if f == "p" and p == "?2027$":
                self.replies += b"\x1b[?2027;0$y"
            return
        if f == "c":
            self.replies += b"\x1b[?62;22c"
            return
        if f == "t" and p == "16":
            self.replies += b"\x1b[6;20;10t"
            return
        a = [int(x) if x.isdigit() else 0 for x in p.split(";")] if p else []
        if f == "H":
            self.y = max(0, min(self.h - 1, (a[0] if a else 1) - 1))
            self.x = max(0, min(self.w - 1, (a[1] if len(a) > 1 else 1) - 1))
            self.wrap = False
        elif f == "K":
            for x in range(self.x, self.w):
                self.g[self.y][x] = self.blank()
        elif f == "J":
            self.g = [[self.blank()] * self.w for _ in range(self.h)]
        elif f == "m":
            self.sgr(a or [0])
        elif f in "ABCD":
            n = a[0] if a and a[0] else 1
            if f == "A": self.y = max(0, self.y - n)
            if f == "B": self.y = min(self.h - 1, self.y + n)
            if f == "C": self.x = min(self.w - 1, self.x + n)
            if f == "D": self.x = max(0, self.x - n)
            self.wrap = False
        elif f == "G":
            self.x, self.wrap = max(0, min(self.w - 1, (a[0] if a else 1) - 1)), False

    def sgr(self, a):
        fg, bg, at = self.pen
        at = set(at)
        i = 0
        while i < len(a):
            v = a[i]
            if v == 0: fg, bg, at = "d", "d", set()
            elif v in (1, 2, 3, 4, 7, 9): at.add(str(v))
            elif v == 22: at -= {"1", "2"}
            elif v == 23: at.discard("3")
            elif v == 24: at.discard("4")
            elif v == 27: at.discard("7")
            elif v == 29: at.discard("9")
            elif 30 <= v <= 37: fg = "i%d" % (v - 30)
            elif 90 <= v <= 97: fg = "i%d" % (v - 82)
            elif 40 <= v <= 47: bg = "i%d" % (v - 40)
            elif 100 <= v <= 107: bg = "i%d" % (v - 92)
            elif v == 39: fg = "d"
            elif v == 49: bg = "d"
            elif v in (38, 48):
                if a[i + 1] == 5:
                    c = "i%d" % a[i + 2]; i += 2
                else:
                    c = "#%02x%02x%02x" % tuple(a[i + 2:i + 5]); i += 4
                if v == 38: fg = c
                else: bg = c
            i += 1
        self.pen = (fg, bg, "".join(sorted(at)))

    def snap(self):
        out = []
        for row in self.g:
            cells = []
            for ch, (fg, bg, at) in row:
                if ch == " ":
                    # As strict as bench/vt.py: a blank's foreground is invisible, its attributes count.
                    fg = fg if "7" in at else "d"
                cells.append((ch, fg, bg, at))
            out.append(cells)
        return out


def run(binary, w, h, steps, env_extra=None, args=("--demo",), kitty=False):
    home = tempfile.mkdtemp(prefix="cellshot-")
    env = {"PATH": "/usr/bin:/bin", "HOME": home, "XDG_CACHE_HOME": home + "/cache",
           "XDG_CONFIG_HOME": home + "/config", "TERM": "xterm-256color", "COLORTERM": "truecolor",
           "LANG": "en_US.UTF-8", "TZ": os.environ.get("TZ", "America/Toronto"), "SUP_IMAGES": "blocks"}
    # RULES.md "Tokens": nothing a run can reach holds a real login.
    os.makedirs(home + "/gh", exist_ok=True)
    env.update(GH_TOKEN="sup-bench-no-token", GITHUB_TOKEN="sup-bench-no-token", GH_CONFIG_DIR=home + "/gh")
    env.update(env_extra or {})
    # A script must never open a real browser or replace the clipboard.
    os.makedirs(home + "/bin")
    for name in ("open", "pbcopy", "xdg-open"):
        with open(home + "/bin/" + name, "w") as f:
            f.write("#!/bin/sh\nexit 0\n")
        os.chmod(home + "/bin/" + name, 0o755)
    env["PATH"] = home + "/bin:" + env["PATH"]
    pid, fd = pty.fork()
    if pid == 0:
        fcntl.ioctl(0, termios.TIOCSWINSZ, struct.pack("HHHH", h, w, w * 10, h * 20))
        os.execve(binary, [binary, *args], env)
    s = Screen(w, h)
    s.kitty = kitty
    total = 0

    def pump(quiet, limit=8.0):
        nonlocal total
        end = time.monotonic() + limit
        got = False
        while time.monotonic() < end:
            r, _, _ = select.select([fd], [], [], quiet if got else min(1.5, limit))
            if not r:
                return
            try:
                d = os.read(fd, 65536)
            except OSError:
                return
            if not d:
                return
            got = True
            total += len(d)
            s.feed(d)
            if s.replies:
                os.write(fd, s.replies)
                s.replies = b""

    shots = []
    try:
        pump(0.35)
        for label, keys in steps:
            if isinstance(keys, tuple):
                # A resize: the new grid starts blank, as a terminal's does when it redraws.
                s.w, s.h = keys
                s.clear()
                s.x = s.y = 0
                fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", keys[1], keys[0], keys[0] * 10, keys[1] * 20))
                pump(0.4)
            elif keys:
                before = total
                if keys.startswith("\x1b[<") and not ("1006" in s.modes and s.modes & {"1000", "1002", "1003"}):
                    keys = ""
                try:
                    os.write(fd, keys.encode())
                except OSError:
                    print("  (%s exited before step %s)" % (binary, label))
                    break
                pump(0.3)
                if total == before:
                    time.sleep(0.05)
            shots.append((label, s.snap()))
    finally:
        try:
            os.kill(pid, signal.SIGTERM)
        except ProcessLookupError:
            pass
        end = time.monotonic() + 2
        while time.monotonic() < end:
            try:
                r, _, _ = select.select([fd], [], [], 0.05)
                if r and not os.read(fd, 65536):
                    break
            except OSError:
                break
        try:
            os.kill(pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
        os.waitpid(pid, 0)
        os.close(fd)
        shutil.rmtree(home, ignore_errors=True)
    return shots


def text_of(shot):
    return "\n".join("".join(c[0] for c in row).rstrip() for row in shot)


def main():
    a = sys.argv[1:]
    mode = a.pop(0)
    size, scen, verbose, kitty = "120x40", None, False, False
    extra = {}
    bins = []
    while a:
        x = a.pop(0)
        if x == "--size": size = a.pop(0)
        elif x == "--scenario": scen = a.pop(0).split(",")
        elif x == "-v": verbose = True
        elif x == "--kitty": kitty = True
        elif x == "--env": extra.update([a.pop(0).split("=", 1)])
        else: bins.append(os.path.abspath(x))
    w, h = map(int, size.split("x"))
    names = scen or list(SCENARIOS)
    env = dict(extra, **({"SUP_IMAGES": "kitty"} if kitty else {}))
    if mode == "dump":
        for n in names:
            for label, shot in run(bins[0], w, h, SCENARIOS[n], env, kitty=kitty):
                print("=== %s/%s" % (n, label))
                print(text_of(shot))
        return 0
    total_bad = total_cells = 0
    for n in names:
        sa = run(bins[0], w, h, SCENARIOS[n], env, kitty=kitty)
        sb = run(bins[1], w, h, SCENARIOS[n], env, kitty=kitty)
        for (label, x), (_, y) in zip(sa, sb):
            bad = [(r, c) for r in range(len(x)) for c in range(len(x[r])) if x[r][c] != y[r][c]]
            total_bad += len(bad)
            total_cells += w * h
            print("%-22s %s %d/%d differ" % (n + "/" + label, "OK " if not bad else "BAD", len(bad), w * h))
            if bad and verbose:
                rows = sorted({r for r, _ in bad})[:4]
                for r in rows:
                    c = next(c for rr, c in bad if rr == r)
                    print("  row %d col %d: %r vs %r" % (r, c, x[r][c], y[r][c]))
                    print("   A|%s|" % "".join(q[0] for q in x[r]))
                    print("   B|%s|" % "".join(q[0] for q in y[r]))
    print("TOTAL %s: %d of %d cells differ" % (size, total_bad, total_cells))
    return 1 if total_bad else 0


if __name__ == "__main__":
    sys.exit(main())
