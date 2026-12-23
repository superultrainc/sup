#!/usr/bin/env python3
"""End-to-end checks of the live paths against fakegh.py, in a pty, with throwaway
XDG folders. Stub `open`, `pbcopy` and `gh` come first on PATH, so nothing leaves.

    python3 -I livetest.py BINARY [case...] [-v]
"""
import json, os, re, select, shutil, signal, struct, subprocess, sys, tempfile, time, fcntl, termios, pty

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
from cellshot import Screen, text_of  # noqa: E402

VERBOSE = "-v" in sys.argv
args = [a for a in sys.argv[1:] if a != "-v"]
BIN = os.path.abspath(args[0])
ONLY = args[1:]


class Session:
    def __init__(self, server=(), argv=(), size=(120, 40), env=None, cache=None, raw_env=False):
        self.tmp = tempfile.mkdtemp(prefix="sup-live-")
        self.log = os.path.join(self.tmp, "log")
        port_file = os.path.join(self.tmp, "port")
        self.server = subprocess.Popen([sys.executable, "-I", os.path.join(HERE, "fakegh.py"), "--log", self.log, "--port-file", port_file, *server])
        end = time.time() + 10
        while not os.path.exists(port_file):
            if time.time() > end:
                raise RuntimeError("fake server did not start")
            time.sleep(0.02)
        base = "http://127.0.0.1:" + open(port_file).read()
        stubs = os.path.join(self.tmp, "bin")
        os.makedirs(stubs)
        self.calls = os.path.join(self.tmp, "calls")
        for name in ("open", "pbcopy", "gh"):
            path = os.path.join(stubs, name)
            with open(path, "w") as f:
                f.write('#!/bin/sh\necho "%s $*" >> "%s"\n' % (name, self.calls))
                if name == "pbcopy":
                    f.write('cat >> "%s"\necho >> "%s"\n' % (self.calls, self.calls))
                if name == "gh":
                    f.write("exit 1\n")
            os.chmod(path, 0o755)
        e = {k: v for k, v in os.environ.items() if not k.startswith(("SUP_", "XDG_", "GH_", "GITHUB_"))}
        for k in ("TERM_PROGRAM", "COLORFGBG", "NO_COLOR", "TMUX", "KITTY_WINDOW_ID"):
            e.pop(k, None)
        e.update(TERM="xterm-256color", COLORTERM="truecolor", SUP_IMAGES="blocks", HOME=self.tmp,
                 XDG_CACHE_HOME=os.path.join(self.tmp, "cache"), XDG_CONFIG_HOME=os.path.join(self.tmp, "config"),
                 SUP_API_BASE=base, PATH=stubs + ":/usr/bin:/bin")
        # RULES.md "Tokens": nothing a run can reach holds a real login.
        os.makedirs(os.path.join(self.tmp, "gh"))
        e.update(GH_TOKEN="sup-bench-no-token", GITHUB_TOKEN="sup-bench-no-token", GH_CONFIG_DIR=os.path.join(self.tmp, "gh"))
        if cache:
            shutil.copytree(cache, e["XDG_CACHE_HOME"])
        e.update(env or {})
        self.env = e
        w, h = size
        master, slave = pty.openpty()
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", h, w, w * 10, h * 20))
        self.proc = subprocess.Popen([BIN, *argv], stdin=slave, stdout=slave, stderr=slave, env=e, start_new_session=True,
                                     preexec_fn=lambda: fcntl.ioctl(0, termios.TIOCSCTTY, 0))
        self.slave = slave
        self.fd = master
        self.screen = Screen(w, h)
        self.screen.kitty = False
        self.raw = b""

    def pump(self, timeout=0.05):
        if not select.select([self.fd], [], [], timeout)[0]:
            return False
        try:
            data = os.read(self.fd, 1 << 16)
        except OSError:
            data = b""
        if not data:
            return False
        self.raw += data
        self.screen.feed(data)
        if self.screen.replies:
            os.write(self.fd, self.screen.replies)
            self.screen.replies = b""
        return True

    def text(self):
        return text_of(self.screen.g)

    def wait(self, needle, timeout=8.0):
        end = time.time() + timeout
        while time.time() < end:
            if needle in self.text():
                return True
            self.pump()
        raise AssertionError("no %r on screen:\n%s" % (needle, self.text()))

    def settle(self, quiet=0.25, cap=6.0):
        end, last = time.time() + cap, time.time()
        while time.time() < end:
            if self.pump(0.05):
                last = time.time()
            elif time.time() - last > quiet:
                return

    def send(self, keys, quiet=0.25):
        os.write(self.fd, keys.encode() if isinstance(keys, str) else keys)
        self.settle(quiet)

    def requests(self):
        if not os.path.exists(self.log):
            return []
        return [json.loads(l) for l in open(self.log)]

    def writes(self):
        return [r for r in self.requests() if r["write"]]

    def called(self):
        return open(self.calls).read() if os.path.exists(self.calls) else ""

    def exit(self, timeout=10.0):
        end = time.time() + timeout
        while time.time() < end:
            self.pump()
            if self.proc.poll() is not None:
                self.settle(0.05, 0.5)
                return self.proc.returncode
        raise AssertionError("still running:\n" + self.text())

    def close(self):
        if self.proc.poll() is None:
            self.proc.kill()
            self.proc.wait()
        self.server.kill()
        self.server.wait()
        os.close(self.fd)
        os.close(self.slave)
        shutil.rmtree(self.tmp, ignore_errors=True)


CASES = {}


def case(fn):
    CASES[fn.__name__] = fn
    return fn


ENTER, ESC, CTRL_S = "\r", "\x1b", "\x13"


@case
def first_load():
    s = Session()
    try:
        s.wait("#1428"); s.wait("65 PRs"); s.wait("up to date")
        s.send(ENTER); s.wait("wants to merge")
        s.send("2"); s.wait("committedPrefix")
        s.send("q"); s.send("q")
        assert s.exit() == 0
        assert not s.writes(), s.writes()
        assert all(r["auth"] in (True, None) for r in s.requests()), "a different token was sent"
        assert os.path.exists(os.path.join(s.tmp, "cache/sup/prs.json")), os.listdir(os.path.join(s.tmp, "cache/sup"))
        keep = tempfile.mkdtemp(prefix="sup-cache-")
        shutil.rmtree(keep)
        shutil.copytree(os.path.join(s.tmp, "cache"), keep)
    finally:
        s.close()
    # The cached list and PR show with GitHub down.
    s = Session(server=("--fail", "/"), cache=keep)
    try:
        s.wait("#1428")
        s.send(ENTER); s.wait("wants to merge")
        s.send("q"); s.send("q")
        assert s.exit() == 0
    finally:
        s.close()
        shutil.rmtree(keep, ignore_errors=True)


@case
def errors():
    s = Session(server=("--fail", "search"))
    try:
        s.wait("Error:"); s.wait("Press R to retry")
        s.send("q"); assert s.exit() == 0
    finally:
        s.close()
    s = Session(server=("--fail", "reviewThreads", "--fail", "/pulls/"))
    try:
        s.wait("up to date")
        s.send(ENTER); s.wait("Error:")
        s.send("2"); s.wait("Error: diff 500")
        s.send("q"); s.send("q"); assert s.exit() == 0
    finally:
        s.close()


@case
def mine_and_argument():
    s = Session(argv=("--mine",))
    try:
        s.wait("up to date")
        q = " ".join(r["body"] for r in s.requests())
        assert "involves:@me" in q and "org:" not in q
        s.send("q"); assert s.exit() == 0
    finally:
        s.close()
    s = Session(argv=("kestrel-labs/kestrel-desktop#1428",))
    try:
        s.wait("wants to merge"); s.wait("kestrel-labs/kestrel-desktop")
        s.send("q"); s.send("q"); assert s.exit() == 0
    finally:
        s.close()


@case
def writes():
    """Each action sends one request, shaped as the baseline's."""
    s = Session()
    try:
        s.wait("up to date")
        s.send("A"); s.send("y"); s.wait("Approved PR")
        s.send("M"); s.send("looks good"); s.send(CTRL_S); s.wait("Commented on PR")
        s.send("D"); s.send("please fix"); s.send(CTRL_S); s.wait("Requested changes")
        s.send(ENTER); s.wait("wants to merge"); s.send("r"); s.wait("Request reviewers"); s.send(ENTER); s.wait("Reviewers:"); s.send("q")
        s.send("g"); s.send("m", 0.6); s.wait("Merge PR"); s.send("y"); s.wait("Merged #", 8)
        s.send("W"); s.send("y"); s.wait("to draft")
        s.send("X"); s.send("y"); s.wait("Closed #")
        s.send("q"); assert s.exit() == 0
        w = [(r["method"], r["path"], r["body"]) for r in s.writes()]
        if VERBOSE:
            for x in w:
                print("   ", x[0], x[1], x[2][:150])
        kinds = " | ".join(x[1] + " " + x[2] for x in w)
        for needle in ('"event":"APPROVE"', "looks good", '"event":"COMMENT"', "REQUEST_CHANGES", "convertPullRequestToDraft", "requested_reviewers", "/merge", '"state":"closed"'):
            assert needle in kinds, needle + " not sent:\n" + kinds
    finally:
        s.close()


@case
def quit_keeps_writes():
    s = Session(server=("--delay", "2"))
    try:
        s.wait("up to date")
        s.send("A"); s.send("y", 0.1)
        s.send("q", 0.1)
        start = time.time()
        assert s.exit(15) == 0
        assert b"Finishing up on GitHub" in s.raw
        assert time.time() - start > 1.0
        assert len(s.writes()) == 1 and not s.writes()[0]["failed"]
    finally:
        s.close()
    s = Session(server=("--delay", "1", "--fail", "/reviews"))
    try:
        s.wait("up to date")
        s.send("M"); s.send("keep me"); s.send(CTRL_S, 0.1); s.send("q", 0.1)
        assert s.exit(15) == 0
        assert b"your text is saved in" in s.raw, s.raw[-600:]
        assert open(os.path.join(s.tmp, "cache/sup/last-review.md")).read() == "keep me"
    finally:
        s.close()


def main():
    failed = 0
    for name, fn in CASES.items():
        if ONLY and name not in ONLY:
            continue
        try:
            fn()
            print("ok   ", name)
        except Exception as e:  # noqa: BLE001
            failed += 1
            print("FAIL ", name, e)
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
