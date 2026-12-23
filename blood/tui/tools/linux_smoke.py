#!/usr/bin/env python3
"""Smoke test of a `sup` terminal build over its demo data. Standard library only, no network.

    python3 -I linux_smoke.py BINARY            compare with linux_smoke.expected.txt beside this file
    python3 -I linux_smoke.py BINARY --record   write that file (done on macOS)

Copy the two files to the machine. Runs the binary in a pty with a fake token and throwaway
directories, presses the usual keys, compares the text of each screen, and checks that the
terminal is as it was after quitting and after SIGTERM. Exits 0 if all of it holds.
"""
import difflib, fcntl, os, pty, re, select, shutil, signal, struct, subprocess, sys, tempfile, termios, time, unicodedata

W, H = 130, 44
HERE = os.path.dirname(os.path.abspath(__file__))
EXPECTED = os.path.join(HERE, "linux_smoke.expected.txt")
ESC = "\x1b"
STEPS = [("list", ""), ("down", "jjj"), ("filter", "/fix"), ("filtered off", ESC), ("help", "?"), ("help off", ESC),
         ("preview", " "), ("preview next", "j"), ("preview off", " "), ("detail", "\r"), ("scrolled", "jjjjjj"),
         ("files", "2"), ("files scrolled", "jjjjjjjj"), ("split", "s"), ("checks", "4"), ("conversation", "1"),
         ("back", ESC), ("palette", "\x0b"), ("palette off", ESC)]
ANSWERS = [(b"\x1b]11;?", b"\x1b]11;rgb:0d0d/1111/1717\x1b\\"), (b"\x1b[16t", b"\x1b[6;20;10t"),
           (b"\x1b[?2027$p", b"\x1b[?2027;2$y"), (b"\x1b[c", b"\x1b[?62;22c")]
MODE = re.compile(rb"\x1b\[\?([\d;]+)([hl])")
# Dates are counted back from today, so a day later they read differently.
DATE = re.compile(r"\b(Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec)[a-z]* +\d{1,2}(, \d{4})?")
CSI = re.compile(rb"\x1b\[([0-9;?<>=$]*)([@-~])")


def screen(raw):
    """The text on screen after `raw`."""
    grid = [[" "] * W for _ in range(H)]
    x = y = 0
    i, n = 0, len(raw)
    while i < n:
        c = raw[i]
        if c == 0x1B:
            m = CSI.match(raw, i)
            if m:
                args, final = m.group(1).decode(), m.group(2)
                if args[:1] not in ("?", "<", ">", "="):
                    a = [int(v) if v.isdigit() else 0 for v in args.split(";")]
                    first = a[0] or 1
                    if final == b"H":
                        y, x = first - 1, (a[1] or 1) - 1 if len(a) > 1 else 0
                    elif final == b"G":
                        x = first - 1
                    elif final == b"A":
                        y -= first
                    elif final == b"B":
                        y += first
                    elif final == b"C":
                        x += first
                    elif final == b"D":
                        x -= first
                    elif final == b"J":
                        grid = [[" "] * W for _ in range(H)]
                    elif final == b"K":
                        grid[y][x:] = [" "] * (W - x)
                    x, y = max(0, min(W - 1, x)), max(0, min(H - 1, y))
                i = m.end()
            elif raw[i + 1:i + 2] in (b"]", b"P", b"_", b"^"):
                end = re.compile(rb"\x07|\x1b\\").search(raw, i + 2)
                i = end.end() if end else n
            else:
                i += 2
        elif c < 0x20 or c == 0x7F:
            if c == 13:
                x = 0
            elif c == 10:
                y = min(y + 1, H - 1)
            i += 1
        else:
            j = i
            while j < n and raw[j] >= 0x20 and raw[j] != 0x7F:
                j += 1
            for ch in raw[i:j].decode("utf-8", "replace"):
                if unicodedata.category(ch) in ("Mn", "Me", "Cf") or 0x1F3FB <= ord(ch) <= 0x1F3FF:
                    continue
                wide = 2 if unicodedata.east_asian_width(ch) in "WF" else 1
                if x + wide > W:
                    break
                grid[y][x] = ch
                if wide == 2:
                    grid[y][x + 1] = ""
                x += wide
            x = min(x, W - 1)
            i = j
    return DATE.sub("<date>", "\n".join("".join(row).rstrip() for row in grid))


def modes_left_on(raw):
    on = set()
    for m in MODE.finditer(raw):
        for p in m.group(1).split(b";"):
            # The cursor is the one mode that is on until turned off.
            if (m.group(2) == b"h") != (p == b"25"):
                on.add(p.decode())
            else:
                on.discard(p.decode())
    return sorted(on)


def shell(binary, report):
    """The app's parent: it holds the terminal open to see how the app leaves it."""
    def settings():
        a = termios.tcgetattr(0)[:4]
        # The kernel sets this one itself while input is waiting.
        a[3] &= ~getattr(termios, "PENDIN", 0)
        return a

    before = settings()
    app = subprocess.Popen([binary, "--demo"])
    with open(report + ".pid", "w") as f:
        f.write(str(app.pid))
    code = app.wait()
    with open(report, "w") as f:
        after = settings()
        if after != before:
            sys.stderr.write("\nflags %r -> %r\n" % (before, after))
        f.write("%d %d" % (code, after == before))


def run(binary, leave):
    tmp = tempfile.mkdtemp(prefix="sup-smoke-")
    master = slave = None
    proc = None
    try:
        os.makedirs(os.path.join(tmp, "gh"))
        env = {"PATH": "/usr/bin:/bin", "HOME": tmp, "XDG_CACHE_HOME": tmp + "/cache", "XDG_CONFIG_HOME": tmp + "/config",
               "TERM": "xterm-256color", "COLORTERM": "truecolor", "LANG": "C.UTF-8", "TZ": "UTC", "SUP_IMAGES": "blocks",
               "GH_TOKEN": "sup-bench-no-token", "GITHUB_TOKEN": "sup-bench-no-token", "GH_CONFIG_DIR": tmp + "/gh"}
        master, slave = pty.openpty()
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", H, W, W * 10, H * 20))
        report = os.path.join(tmp, "report")
        proc = subprocess.Popen([sys.executable, "-I", os.path.abspath(__file__), "--shell", binary, report],
                                stdin=slave, stdout=slave, stderr=slave, env=env, start_new_session=True,
                                preexec_fn=lambda: fcntl.ioctl(0, termios.TIOCSCTTY, 0))
        raw = bytearray()
        answered = [0]

        def pump(quiet=0.4, limit=10.0):
            end = time.time() + limit
            while time.time() < end:
                if not select.select([master], [], [], quiet)[0]:
                    return
                try:
                    data = os.read(master, 1 << 16)
                except OSError:
                    return
                if not data:
                    return
                raw.extend(data)
                for ask, reply in ANSWERS:
                    if raw.find(ask, answered[0]) >= 0:
                        os.write(master, reply)
                answered[0] = max(0, len(raw) - 8)

        pump(1.0)
        shots = []
        for label, keys in STEPS:
            if keys:
                os.write(master, keys.encode())
                pump()
            shots.append((label, screen(bytes(raw))))
        with open(report + ".pid") as f:
            app = int(f.read())
        if leave == "quit":
            os.write(master, b"q")
        else:
            os.kill(app, signal.SIGTERM)
        end = time.time() + 5
        while proc.poll() is None and time.time() < end:
            pump(0.1, 0.5)
        pump(0.2, 1.0)
        problems = []
        if proc.poll() is None:
            os.kill(app, signal.SIGKILL)
            problems.append("%s: still running" % leave)
        else:
            with open(report) as f:
                code, restored = map(int, f.read().split())
            if leave == "quit" and code != 0:
                problems.append("quit: exit %d" % code)
            if not restored:
                problems.append("%s: terminal settings not restored %s" % (leave, raw[raw.rfind(b"flags"):].decode(errors="replace").strip()))
        if modes_left_on(bytes(raw)):
            problems.append("%s: modes left on %s" % (leave, modes_left_on(bytes(raw))))
        return shots, problems
    finally:
        if proc and proc.poll() is None:
            proc.kill()
            proc.wait()
        for fd in (master, slave):
            if fd is not None:
                os.close(fd)
        shutil.rmtree(tmp, ignore_errors=True)


def main():
    if sys.argv[1] == "--shell":
        return shell(sys.argv[2], sys.argv[3])
    binary = os.path.abspath(sys.argv[1])
    shots, problems = run(binary, "quit")
    got = "".join("=== %s\n%s\n" % s for s in shots)
    if "--record" in sys.argv:
        with open(EXPECTED, "w", encoding="utf-8") as f:
            f.write(got)
        print("recorded %d screens" % len(shots))
    else:
        with open(EXPECTED, encoding="utf-8") as f:
            want = f.read()
        if got != want:
            diff = list(difflib.unified_diff(want.split("\n"), got.split("\n"), "expected", "got", lineterm="", n=1))
            problems.append("screens differ:\n" + "\n".join(diff[:60]))
    problems += run(binary, "SIGTERM")[1]
    for p in problems:
        print("FAIL", p)
    if not problems:
        print("ok: %d screens, terminal restored after q and SIGTERM" % len(shots))
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
