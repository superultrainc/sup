#!/usr/bin/env python3
"""Terminal modes over a whole session, Rust against Blood, which a cell diff can't see.

    python3 -I modes.py RUST BLOOD [-v]

Each binary runs `--demo` in a pty under a tiny shell of our own, so job control works.
Every mode on at start must match, and after every way out none may still be on.
(SIGKILL can't be handled; neither app opens an editor.)
"""
import fcntl, os, pty, re, select, shutil, signal, struct, sys, tempfile, termios, time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import cellshot

W, H = 130, 44
# Cursor visibility is on until turned off.
NORMAL = {"?25"}
# Asked for by one side only, both harmless: 2048 is in-band resize reports.
ONLY_BLOOD = {"?2048"}
TOKEN = re.compile(rb"\x1b\[\?([\d;]+)([hl])|\x1b\[([>=<])([\d;]*)u|\x1b([=>])|\x1b\[(\d*) q|\x1b\](\d+);|\x1b_Ga=(T|d,d=A)")
# The terminal answers these, as a modern one would.
ANSWERS = [(b"\x1b]11;?", b"\x1b]11;rgb:0000/0000/0000\x1b\\"), (b"a=q", b"\x1b_Gi=31;OK\x1b\\"),
           (b"\x1b[16t", b"\x1b[6;20;10t"), (b"\x1b[?2027$p", b"\x1b[?2027;2$y"), (b"\x1b[c", b"\x1b[?62;22c")]


class Run:
    def __init__(self, binary):
        self.home = tempfile.mkdtemp(prefix="modes-")
        os.makedirs(self.home + "/bin")
        os.makedirs(self.home + "/gh")
        for name in ("open", "pbcopy", "xdg-open"):
            with open(self.home + "/bin/" + name, "w") as f:
                f.write("#!/bin/sh\nexit 0\n")
            os.chmod(self.home + "/bin/" + name, 0o755)
        env = {"PATH": self.home + "/bin:/usr/bin:/bin", "HOME": self.home, "XDG_CACHE_HOME": self.home + "/cache",
               "XDG_CONFIG_HOME": self.home + "/config", "TERM": "xterm-256color", "COLORTERM": "truecolor",
               "LANG": "en_US.UTF-8", "GH_TOKEN": "sup-bench-no-token", "GITHUB_TOKEN": "sup-bench-no-token",
               "GH_CONFIG_DIR": self.home + "/gh"}
        status_r, status_w = os.pipe()
        go_r, go_w = os.pipe()
        self.status, self.go = status_r, go_w
        self.shell, self.fd = pty.fork()
        if self.shell == 0:
            os.close(status_r)
            os.close(go_w)
            shell(os.path.abspath(binary), env, status_w, go_r)
        os.close(status_w)
        os.close(go_r)
        fcntl.ioctl(self.fd, termios.TIOCSWINSZ, struct.pack("HHHH", H, W, W * 10, H * 20))
        os.write(go_w, b"g")
        self.pid = int(self.line())
        self.raw = b""
        self.answered = 0
        self.pump(1.0)

    def line(self, timeout=5.0):
        out = b""
        end = time.time() + timeout
        while not out.endswith(b"\n"):
            if not select.select([self.status], [], [], max(0, end - time.time()))[0]:
                return ""
            c = os.read(self.status, 1)
            if not c:
                break
            out += c
        return out.decode().strip()

    def pump(self, quiet=0.3, limit=5.0):
        end = time.time() + limit
        while time.time() < end:
            if not select.select([self.fd], [], [], quiet)[0]:
                return
            try:
                data = os.read(self.fd, 1 << 16)
            except OSError:
                return
            if not data:
                return
            self.raw += data
            for ask, reply in ANSWERS:
                at = self.raw.find(ask, self.answered)
                if at >= 0:
                    os.write(self.fd, reply)
            self.answered = max(0, len(self.raw) - 8)

    def send(self, keys):
        os.write(self.fd, keys)
        self.pump()

    def cooked(self):
        flags = termios.tcgetattr(self.fd)[3]
        return bool(flags & termios.ICANON) and bool(flags & termios.ECHO)

    def close(self):
        for pid in (getattr(self, "pid", 0), self.shell):
            try:
                if pid:
                    os.kill(pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
        os.waitpid(self.shell, 0)
        os.close(self.fd)
        os.close(self.status)
        os.close(self.go)
        shutil.rmtree(self.home, ignore_errors=True)


def shell(binary, env, status, go):
    """Runs the app as a foreground job and reports when it stops or ends."""
    signal.signal(signal.SIGTTOU, signal.SIG_IGN)
    os.read(go, 1)
    app = os.fork()
    if app == 0:
        os.setpgid(0, 0)
        os.tcsetpgrp(0, os.getpid())
        signal.signal(signal.SIGTTOU, signal.SIG_DFL)
        os.execve(binary, [binary, "--demo"], env)
    os.write(status, b"%d\n" % app)
    while True:
        _, st = os.waitpid(app, os.WUNTRACED)
        if os.WIFSTOPPED(st):
            os.write(status, b"stopped\n")
            os.read(go, 1)
            os.tcsetpgrp(0, app)
            os.killpg(app, signal.SIGCONT)
            continue
        os.write(status, b"exit %d\n" % (os.WEXITSTATUS(st) if os.WIFEXITED(st) else -os.WTERMSIG(st)))
        # The terminal stays open until the test has read its settings.
        os.read(go, 1)
        os._exit(0)


def modes(raw):
    """The modes left on after `raw`."""
    on = set()
    for m in TOKEN.finditer(raw):
        private, hl, kitty, _, keypad, shape, osc, image = m.groups()
        if private:
            for p in private.split(b";"):
                name = "?" + p.decode()
                if (hl == b"h") != (name in NORMAL):
                    on.add(name)
                else:
                    on.discard(name)
        elif kitty:
            on.discard("kitty keys") if kitty == b"<" else on.add("kitty keys")
        elif keypad:
            on.add("keypad") if keypad == b"=" else on.discard("keypad")
        elif shape:
            on.add("cursor shape") if shape not in (b"", b"0") else on.discard("cursor shape")
        elif osc and osc in (b"0", b"1", b"2"):
            on.add("title")
        elif image:
            on.add("kitty images") if image == b"T" else on.discard("kitty images")
    # Synchronized output is a bracket around each frame.
    return on


def screen(raw):
    s = cellshot.Screen(W, H)
    s.kitty = True
    s.feed(raw)
    # A placeholder's colour is its image's id, which is new when the picture is sent again.
    return [[(c[0], "id") + c[2:] if c[0].startswith("\U0010eeee") else c for c in row] for row in s.snap()]


def session(binary, how):
    r = Run(binary)
    out = {}
    try:
        r.send(b"\r")
        r.send(b"j")
        out["running"] = modes(r.raw)
        if how == "suspend":
            r.send(b"\x1a")
            out["after typed ctrl+z"] = modes(r.raw)
            os.killpg(r.pid, signal.SIGTSTP)
            r.pump()
            state = r.line(3.0)
            out["stopped"] = state == "stopped"
            if state == "stopped":
                out["while stopped"] = modes(r.raw)
                out["cooked while stopped"] = r.cooked()
                before = screen(r.raw)
                mark = len(r.raw)
                os.write(r.go, b"c")
                r.pump(0.5)
                after = screen(r.raw[mark:])
                out["redrawn"] = after == before
                # Stopping freed the images, so any still on screen must be sent again.
                out["images back"] = "\U0010eeee" not in cellshot.text_of(after) or b"a=T" in r.raw[mark:]
                r.send(b"j")
                out["after fg"] = modes(r.raw)
            how = "q"
        if how == "q":
            for _ in range(3):
                r.send(b"q")
        elif how == "ctrl+c":
            r.send(b"\x03")
        else:
            os.kill(r.pid, getattr(signal, how))
        r.pump(0.5)
        state = r.line(5.0)
        out["ended"] = state
        out["left on"] = modes(r.raw)
        out["cooked"] = r.cooked()
        out["raw"] = r.raw
    finally:
        r.close()
    return out


def main():
    a = [x for x in sys.argv[1:] if x != "-v"]
    verbose = "-v" in sys.argv
    bad = 0
    for how in ("q", "ctrl+c", "suspend", "SIGTERM", "SIGHUP", "SIGINT", "SIGQUIT", "SIGABRT", "SIGSEGV"):
        rust, blood = session(a[0], how), session(a[1], how)
        problems = []
        if blood["running"] - ONLY_BLOOD != rust["running"]:
            problems.append("running: rust %s blood %s" % (sorted(rust["running"]), sorted(blood["running"])))
        if blood["left on"] or not blood["cooked"] or not blood["ended"]:
            problems.append("after exit: left on %s cooked %s %s" % (sorted(blood["left on"]), blood["cooked"], blood["ended"] or "still running"))
        if how == "suspend":
            if not blood["stopped"]:
                problems.append("did not stop on SIGTSTP")
            else:
                if blood["while stopped"] or not blood["cooked while stopped"]:
                    problems.append("while stopped: on %s cooked %s" % (sorted(blood["while stopped"]), blood["cooked while stopped"]))
                if blood["after fg"] != blood["running"]:
                    problems.append("after fg: %s" % sorted(blood["after fg"]))
                if not blood["redrawn"]:
                    problems.append("after fg the screen differs from before")
                if not blood["images back"]:
                    problems.append("after fg the images were not sent again")
        bad += bool(problems)
        print("%-8s %s" % (how, "FAIL " + "; ".join(problems) if problems else "ok"))
        print("         rust left on %s cooked %s %s%s" % (sorted(rust["left on"]), rust["cooked"], rust["ended"] or "still running",
              "" if how != "suspend" else " | stopped %s, while stopped on %s" % (rust["stopped"], sorted(rust.get("while stopped", [])))))
        if verbose:
            print("         blood start %r" % blood["raw"][:220])
            print("         blood end   %r" % blood["raw"][-220:])
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
