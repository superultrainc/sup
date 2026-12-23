#!/usr/bin/env python3
"""End-to-end checks of the live paths against fakegh.py, in a pty, with throwaway
XDG folders. Stub `open`, `pbcopy` and `gh` come first on PATH, so nothing leaves.

    python3 -I livetest.py BINARY [case...] [-v]
"""
import hashlib, io, re, tarfile
import json, os, re, select, shutil, signal, struct, subprocess, sys, tempfile, time, fcntl, termios, pty

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
from cellshot import Screen, text_of  # noqa: E402

VERBOSE = "-v" in sys.argv
args = [a for a in sys.argv[1:] if a != "-v"]
BIN = os.path.abspath(args[0])
ONLY = args[1:]


class Session:
    def __init__(self, server=(), argv=(), size=(120, 40), env=None, cache=None, binary=None):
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
                    f.write("exit ${STUB_GH_EXIT:-1}\n")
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
        self.proc = subprocess.Popen([binary or BIN, *argv], stdin=slave, stdout=slave, stderr=slave, env=e, start_new_session=True,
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

    def wait_gone(self, needle, timeout=8.0):
        end = time.time() + timeout
        while needle in self.text():
            if time.time() > end:
                raise AssertionError("still on screen: %r" % needle)
            self.pump()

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


def assets(s):
    return [e for e in s.requests() if "/user-attachments/" in e["path"]]


@case
def images():
    s = Session(["--images"])
    try:
        s.wait("#1428"); s.wait("up to date")
        s.send(ENTER); s.wait("▀"); s.wait("gone · image unavailable"); s.wait("bad · image unavailable")
        s.send("i"); s.wait("Image 1 of 4"); s.wait_gone("loading full size")
        s.send("l"); s.wait("Image 2 of 4"); s.wait("gone · image unavailable")
        s.send("q"); s.wait("wants to merge")
        s.send("2"); s.wait("committedPrefix"); s.send("G"); s.wait("Binary file · 2.0 KB → 4.0 KB (+2.0 KB)")
        stored = os.listdir(os.path.join(s.env["XDG_CACHE_HOME"], "sup", "img"))
        assert len(stored) == 2, ("only decodable downloads are kept", stored)
        assert all(e["auth"] is not False for e in assets(s)), assets(s)
        s.send("q"); s.send("q")
        kept = os.path.join(s.tmp, "kept")
        shutil.copytree(s.env["XDG_CACHE_HOME"], kept)
        again = Session(["--images"], cache=kept)
        try:
            again.wait("#1428"); again.wait("up to date")
            again.send(ENTER); again.wait("▀")
            assert not [e for e in assets(again) if e["path"].endswith(("/shot", "/anim"))], "cached images are not fetched again"
        finally:
            again.close()
    finally:
        s.close()


@case
def kitty_images():
    s = Session(["--images"], env={"SUP_IMAGES": "kitty"})
    try:
        s.wait("#1428"); s.wait("up to date")
        s.send(ENTER); s.wait("\U0010eeee")
        end = time.time() + 5
        while b"s=3,v=1" not in s.raw and time.time() < end:
            s.pump()
        assert b"\x1b_Ga=T,U=1,f=100,t=d,i=" in s.raw, "no transmission"
        assert b"a=f,f=100" in s.raw and b"s=3,v=1" in s.raw, "no animation"
        first = s.raw.index(b"\x1b_Ga=T,U=1")
        assert first < s.raw.index("\U0010eeee".encode()), "data goes before its cells"
        s.send("q"); s.send("q")
        end = time.time() + 5
        while s.proc.poll() is None and time.time() < end:
            s.pump()
        s.pump()
        assert b"\x1b_Ga=d,d=A,q=2" in s.raw, "images not freed on exit"
    finally:
        s.close()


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


CTRL_K = "\x0b"
SIGNED_OUT = {"GH_TOKEN": "", "GITHUB_TOKEN": ""}


def palette(s, query):
    s.send(CTRL_K)
    s.send(query)
    s.send(ENTER)


@case
def sign_in():
    s = Session(env=SIGNED_OUT)
    try:
        s.wait("Sign in to GitHub"); s.wait("Press r to use that"); s.wait("Quit")
        assert not s.requests() or all(r["auth"] is None for r in s.requests()), s.requests()
        # gh has no login either.
        s.send("r"); s.wait("gh auth login")
        os.write(s.fd, ENTER.encode()); s.wait("WDJB-MJHT"); s.wait("Waiting for GitHub")
        assert "open https://github.com/login/device" in s.called(), s.called()
        assert "WDJB-MJHT" in s.called(), "the code was not copied"
        s.wait("Signed in to GitHub", 20); s.wait("#1428")
        token = os.path.join(s.tmp, "config/sup/oauth_token")
        assert open(token).read() == "test-token" and os.stat(token).st_mode & 0o777 == 0o600
        palette(s, "sign out"); s.wait("not signed in to GitHub"); s.wait("Press r to use that")
        assert not os.path.exists(token) and not os.path.exists(os.path.join(s.tmp, "cache/sup/prs.json"))
        s.send(ESC); assert s.exit() == 0
    finally:
        s.close()
    s = Session(server=("--device", "access_denied"), env=SIGNED_OUT)
    try:
        s.wait("Sign in to GitHub")
        s.send(ENTER); s.wait("Sign-in was cancelled on GitHub.", 20)
        s.send(ESC); assert s.exit() == 0
    finally:
        s.close()


@case
def feedback_and_star():
    s = Session()
    try:
        s.wait("up to date")
        palette(s, "feedback"); s.wait("Send feedback")
        s.send(CTRL_S); s.wait("Please enter a short summary")
        s.send("It flickers"); s.send("\t"); s.send("line one"); s.send(ENTER); s.send("line two")
        s.send(ESC); palette(s, "feedback"); s.wait("It flickers"); s.wait("line two")
        s.send(CTRL_S); s.wait("Feedback submitted (#42 in superultrainc/sup)")
        post = [r for r in s.writes() if r["path"].endswith("/issues")]
        assert len(post) == 1, s.writes()
        body = json.loads(post[0]["body"])
        assert body["title"] == "[Feedback] It flickers", body
        assert body["body"].startswith("line one\nline two\n\n---") and "(terminal)" in body["body"], body
        assert "issues/42" in s.called()
        palette(s, "star"); s.wait("Starred superultrainc/sup")
        s.send("q"); assert s.exit() == 0
        assert [r for r in s.writes() if r["method"] == "PUT" and r["path"] == "/user/starred/superultrainc/sup"], s.writes()
    finally:
        s.close()
    s = Session(server=("--fail", "PUT /user/starred", "--fail", "/issues"))
    try:
        s.wait("up to date")
        palette(s, "star"); s.wait("to star on GitHub")
        assert "open -g https://github.com/superultrainc/sup" in s.called(), s.called()
        palette(s, "feedback"); s.send("x"); s.send(CTRL_S); s.wait("injected failure")
        s.send(ESC); s.send("q"); assert s.exit() == 0
    finally:
        s.close()


@case
def lost_login():
    s = Session(server=("--expired",))
    try:
        s.wait("Sign in to GitHub", 15)
        os.write(s.fd, ESC.encode()); assert s.exit() == 0
    finally:
        s.close()


def make_release(folder, payload, tamper=False):
    os.makedirs(folder)
    buf = io.BytesIO()
    with tarfile.open(fileobj=buf, mode="w:gz") as t:
        for name, data in (("README.md", b"readme\n"), ("sup", payload)):
            info = tarfile.TarInfo(name)
            info.size, info.mode = len(data), 0o755
            t.addfile(info, io.BytesIO(data))
    name = "sup_darwin_arm64.tar.gz"
    open(os.path.join(folder, name), "wb").write(buf.getvalue())
    digest = "0" * 64 if tamper else hashlib.sha256(buf.getvalue()).hexdigest()
    open(os.path.join(folder, "checksums.txt"), "w").write("%s  %s\n" % (digest, name))
    url = "https://github.com/superultrainc/sup/releases/download/v9.9.9/"
    json.dump({"tag_name": "v9.9.9", "body": "- A note\u001b]0;pwn\u0007 here", "assets": [
        {"name": n, "browser_download_url": url + n, "size": os.path.getsize(os.path.join(folder, n))} for n in (name, "checksums.txt")]},
        open(os.path.join(folder, "latest.json"), "w"))


def update_setup(tamper=False):
    root = tempfile.mkdtemp(prefix="sup-update-")
    marker = os.path.join(root, "restarted")
    payload = ('#!/bin/sh\necho "restarted $*" > "%s"\n' % marker).encode()
    make_release(os.path.join(root, "release"), payload, tamper)
    exe = os.path.join(root, "bin", "sup")
    os.makedirs(os.path.dirname(exe))
    shutil.copy(BIN, exe)
    return root, exe, payload, marker


@case
def update_command():
    for tamper in (True, False):
        root, exe, payload, _ = update_setup(tamper)
        before = open(exe, "rb").read()
        s = Session(server=("--release", os.path.join(root, "release")), argv=("update",), binary=exe)
        try:
            code = s.exit(30)
            s.settle()
            if tamper:
                assert code == 1 and "checksum mismatch" in s.raw.decode(), (code, s.raw)
                assert open(exe, "rb").read() == before
            else:
                assert code == 0 and "Updated" in s.raw.decode(), (code, s.raw)
                assert open(exe, "rb").read() == payload and os.stat(exe).st_mode & 0o777 == 0o755
            assert os.listdir(os.path.dirname(exe)) == ["sup"], os.listdir(os.path.dirname(exe))
            assert all(r["auth"] is None for r in s.requests() if "/download/" in r["path"]), s.requests()
        finally:
            s.close()
            shutil.rmtree(root)


@case
def update_dialog():
    root, exe, payload, marker = update_setup()
    s = Session(server=("--release", os.path.join(root, "release")), argv=("-m",), binary=exe)
    try:
        s.wait("sup v9.9.9 available")
        palette(s, "updates"); s.wait("sup v9.9.9 is available"); s.wait("A note]0;pwn here")
        assert b"\x1b]0;pwn" not in s.raw
        s.send(ENTER); s.wait("sup v9.9.9 is installed", 30)
        assert open(exe, "rb").read() == payload
        os.write(s.fd, ENTER.encode())
        assert s.exit() == 0
        assert open(marker).read().strip() == "restarted -m"
    finally:
        s.close()
        shutil.rmtree(root)
    root, exe, payload, _ = update_setup()
    s = Session(server=("--release", os.path.join(root, "release")), binary=exe)
    try:
        s.wait("sup v9.9.9 available")
        palette(s, "updates"); s.wait("is available")
        s.send("s"); s.wait("Skipping v9.9.9")
        s.send("q"); assert s.exit() == 0
        assert json.load(open(os.path.join(s.tmp, "cache/sup/update-check.json")))["skipped"] == "v9.9.9"
    finally:
        s.close()
        shutil.rmtree(root)


@case
def checkout():
    for gh_exit in ("0", "1"):
        dev = tempfile.mkdtemp(prefix="sup-dev-")
        sel = os.path.join(dev, "selection")
        s = Session(env={"SUP_DEV_DIR": dev, "SUP_SELECTION_FILE": sel, "STUB_GH_EXIT": gh_exit})
        try:
            s.wait("up to date")
            s.send("/"); s.send("#1403"); s.send(ENTER)
            s.send("/"); s.send(ESC)
            s.send("g")
            row = next(l for l in s.text().split("\n") if "\u258c" in l or "#14" in l)
            number = re.search(r"#(\d+)", row).group(1)
            repo = None
            for r in json.load(open(os.path.join(HERE, "../../core/testdata/demo.json")))["prs"]:
                if str(r["pr"]["number"]) == number:
                    repo = r["pr"]["repository"]["name"]
            path = os.path.join(dev, repo)
            for cmd in (["init", "-q", path], ["-C", path, "remote", "add", "origin", "https://github.com/kestrel-labs/%s.git" % repo]):
                subprocess.run(["git", *cmd], check=True)
            palette(s, "checkout")
            code = s.exit()
            s.settle()
            assert "gh pr checkout %s --repo kestrel-labs/%s" % (number, repo) in s.called(), s.called()
            if gh_exit == "0":
                assert code == 0 and open(sel).read() == path, (code, s.raw[-400:])
            else:
                assert code == 1 and b"gh pr checkout failed" in s.raw and not os.path.exists(sel), (code, s.raw[-400:])
        finally:
            s.close()
            shutil.rmtree(dev)


@case
def workflows():
    s = Session(argv=("kestrel-labs/audio-engine#1403",))
    try:
        s.wait("wants to merge", 15); s.wait("#1403")
        palette(s, "workflows"); s.wait("Approve 2 workflows")
        s.send("y"); s.wait("Approved 2 workflows on #1403")
        runs = [r for r in s.writes() if r["path"].endswith("/approve")]
        assert len(runs) == 2 and runs[0]["method"] == "POST", s.writes()
        s.send("q"); s.send("q"); assert s.exit() == 0
    finally:
        s.close()


# What the renderer itself writes: cursor moves, resets and styles, clears, modes and the
# start-up questions. Anything else in the stream came from the data. An erase counts only
# where the renderer puts one: a full clear and a row clear after their reset, and the
# erase to the end of a row only with the next move or reset right behind it.
OURS = re.compile(rb"\x1b\[0m\x1b\[2J|\x1b\[0m\x1b\[\d+;1H\x1b\[2K|\x1b\[K(?=\x1b\[\d+;\d+H|\x1b\[0(;\d+)*m)|"
                  rb"\x1b\[\d+;\d+H|\x1b\[0(;\d+)*m|\x1b\[[?<>=][\d;]*(\$p|[hlu])|\x1b\[16t|\x1b\[c|\x1b\]11;\?\x1b\\|"
                  rb"\x1b_Gi=31,[^\x1b]*\x1b\\|\x1b\]8;;\x1b\\|\x1b\[r")


def leaks(raw):
    bad = []
    rest = OURS.sub(b"", raw)
    for m in re.finditer(rb"[\x00-\x09\x0b\x0c\x0e-\x1f\x7f]|\xc2[\x80-\x9f]|\r(?!\n)", rest):
        bad.append(rest[max(0, m.start() - 30):m.end() + 30])
    return bad


def clean(s, what):
    found = leaks(s.raw)
    assert not found, (what, len(found), found[:4])


def press(s, keys, quiet=0.25):
    """Sends unless the app has gone; an error screen leaves on the first q."""
    s.pump()
    if s.proc.poll() is None:
        s.send(keys, quiet)


@case
def hostile():
    s = Session(["--hostile"])
    try:
        s.wait("PRs"); s.wait("up to date")
        press(s, " "); press(s, "j"); press(s, " ")
        press(s, ENTER); s.wait("Conversation")
        for keys in ("j", "G", "g", "2", "G", "\x15", "s", "3", "4", "1", "i"):
            press(s, keys)
        for i, keys in enumerate(("l", "l", ESC, "r", "a", ESC, "M", "@e", ESC, "c", "C", "?", ESC, "/", "e", ESC, "\x0b", "a", ESC)):
            press(s, keys)
            assert s.proc.poll() is None, ("exited at step", i, keys)
        assert s.proc.poll() is None, "exited early"
        press(s, "q")
        s.settle(0.5, 3.0)
        clean(s, "screens")
        assert len(s.raw) > 20000, "nothing was drawn"
    finally:
        s.close()


@case
def hostile_errors():
    for fail, extra in (("search", []), ("search", ["--fail", "gqlerror"]), ("/pulls/", []), ("pullRequest(number", ["--fail", "gqlerror"]),
                        ("assignableUsers", []), ("viewer", [])):
        s = Session(["--hostile", "--fail", fail, *extra])
        try:
            s.settle(1.0)
            for keys in (ENTER, "2", "1", "r", ESC, "q", "q"):
                press(s, keys)
            s.settle(0.5, 3.0)
            assert "boom" in s.raw.decode("utf-8", "replace") or fail in ("assignableUsers", "viewer"), ("the error never showed", fail)
            clean(s, fail)
        finally:
            s.close()


@case
def hostile_write_errors():
    # The failure arrives in the status line, and again on stderr when quit doesn't wait for it on screen.
    for delay in ("0", "2"):
        s = Session(["--hostile", "--delay", delay, "--fail", "/merge ", "--fail", "addPullRequestReview", "--fail", "/issues", "--fail", "/reviews"])
        try:
            # A leak can wreck the screen being waited on, so look for one before giving up.
            try:
                s.wait("PRs"); s.wait("up to date")
                stuck = None
            except AssertionError as e:
                stuck = e
            press(s, "A"); press(s, "y", 0.3 if delay == "0" else 0.05)
            press(s, "m"); press(s, "y", 0.3 if delay == "0" else 0.05)
            s.settle(0.5)
            press(s, "q")
            s.settle(1.0, 10.0)
            clean(s, "writes, delay " + delay)
            if stuck:
                raise stuck
        finally:
            s.close()


def repaint(s, w, h):
    """The whole screen drawn again, so two runs can be compared whatever order things loaded in."""
    for rows in (h - 1, h):
        s.settle(0.4)
        mark = len(s.raw)
        fcntl.ioctl(s.slave, termios.TIOCSWINSZ, struct.pack("HHHH", rows, w, w * 10, rows * 20))
        end = time.time() + 5
        while b"\x1b[2J" not in s.raw[mark:] and time.time() < end:
            s.pump()
        s.settle(0.4)
    frame = s.raw[s.raw.rindex(b"\x1b[0m\x1b[2J"):]
    return frame[:frame.index(b"\x1b[?2026l")]


def walk(server):
    """The frames of a tour through everything that shows GitHub text, and the marks seen."""
    w, h = 200, 55
    s = Session(server, size=(w, h))
    try:
        s.wait("PRs"); s.wait("up to date")
        frames, seen = [], set()

        def shot():
            frames.append(repaint(s, w, h))
            seen.update(re.findall(r"mq\d\d", s.text()))

        shot()
        s.send(" "); shot()
        s.send(" ")
        s.send(ENTER); s.wait("Conversation"); s.settle(1.0); shot()
        for keys in ("G", "g", "2", "G", "g", "3", "4", "G"):
            s.send(keys); shot()
        s.send("q"); shot()
        s.send("q")
        assert s.exit() == 0
        clean(s, "injected")
        return frames, seen
    finally:
        s.close()


@case
def hostile_erase():
    """Erase sequences in GitHub text, which look just like the renderer's: every screen must come
    out byte for byte as it does when the data never held them."""
    for extra in (("--json", "lower"), ("--json", "upper"), ("--json", "utf8"), ("--fail", "/pulls/")):
        got, seen = walk(["--inject", "raw", *extra])
        want, _ = walk(["--inject", "clean", *extra])
        assert len(seen) >= 8, ("the injected text never showed", sorted(seen))
        assert len(got) == len(want) == 12, (len(got), len(want))
        for n, (a, b) in enumerate(zip(got, want)):
            at = next((i for i in range(min(len(a), len(b))) if a[i] != b[i]), min(len(a), len(b)))
            assert a == b, (extra, "screen", n, a[max(0, at - 60):at + 60], b[max(0, at - 60):at + 60])


@case
def curl_failures():
    """curl gone, too old, killed, or cut off: each says so, none shows an empty list."""
    stubs = {
        "missing": (None, "could not run curl; sup needs curl"),
        "old": ('echo "curl: option --data-raw: is unknown" >&2; exit 2', "needs curl 7.43"),
        "killed": ("printf '{\"data\":'; kill -9 $$", "curl was killed by signal 9"),
        "cut off": ("printf '{\"data\":\\n200'; echo 'curl: (18) transfer closed' >&2; exit 18", "curl: (18) transfer closed"),
    }
    for name, (body, said) in stubs.items():
        tmp = tempfile.mkdtemp(prefix="sup-curl-")
        if body:
            with open(tmp + "/curl", "w") as f:
                f.write("#!/bin/sh\ncat >/dev/null\n" + body + "\n")
            os.chmod(tmp + "/curl", 0o755)
        s = Session(env={"PATH": tmp + ":/bin"}, size=(160, 40))
        try:
            s.wait("Error:")
            s.wait("Press R to retry")
            assert said in s.text(), (name, s.text())
            s.send("q")
            assert s.exit() == 0
        finally:
            s.close()
            shutil.rmtree(tmp)


# The Rust build, which the terminal behaviour is compared with.
BASELINE = os.path.join(os.path.dirname(os.path.abspath(__file__)), "../../../../bin/rust/sup")


def tool(*args):
    done = subprocess.run([sys.executable, "-I", os.path.join(os.path.dirname(os.path.abspath(__file__)), args[0]), *args[1:]],
                          capture_output=True, text=True, timeout=280)
    assert done.returncode == 0, "\n".join(l for l in done.stdout.splitlines() if " OK " not in l)


@case
def terminal_modes():
    tool("modes.py", BASELINE, BIN)


@case
def mouse():
    for size in ("130x44", "200x50"):
        tool("cellshot.py", "diff", BASELINE, BIN, "--scenario", "mouse", "--size", size, "-v")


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
