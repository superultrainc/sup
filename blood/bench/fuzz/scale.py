"""Growth of time and traps on adversarial shapes: size n, 2n, 4n for baseline and blood.

    nice python3 -I scale.py --blood PATH [--only WORKLOAD] [--n 100000]

Flags a shape when blood's time grows more than 2x past linear (4x size over 8x time),
when blood is over 5x slower than the baseline at 4n, or when the outputs differ.
"""
import argparse, json, os, subprocess, tempfile, time

HERE = os.path.dirname(os.path.abspath(__file__))
BASE = os.path.abspath(os.path.join(HERE, "../../../../bench/bin/bench-core-baseline"))


def rep(unit, size, head="", tail=""):
    return (head + unit * max(1, size // len(unit)) + tail).encode()


def hunk(body, path="a.rs"):
    return ("diff --git a/%s b/%s\n@@ -1,999999 +1,999999 @@\n" % (path, path)).encode() + body


def shapes():
    out = []
    for name, unit in [("open-bracket", "["), ("open-image", "!["), ("star", "*"), ("stars", "**a "), ("backtick", "`"), ("ticks", "`a`` "),
                       ("angle", "<"), ("open-a", "<a "), ("quote", "> "), ("link", "[a]("), ("url", "http://"), ("details", "<details>"),
                       ("close-details", "</details>"), ("comment", "<!--"), ("amp", "&"), ("img", "<img "), ("image", "![a](x "), ("under", "_a "),
                       ("tilde", "~~"), ("lines", "a\n"), ("blank", "\n"), ("fences", "```\n"), ("hashes", "# \n"), ("summary", "<summary>"),
                       ("bullets", "- a\n"), ("pipes", "|"), ("rows", "|a|\n|-|\n"), ("br", "<br>"), ("table-br", "a|<br>\n"), ("picture", "<picture>"),
                       ("table", "<table><tr><td>"), ("headings", "<h1>"), ("code", "<code>"), ("paren", "[](("), ("src", "<img src="), ("linked", "[![a](b)](")]:
        out.append(("markdown", name, lambda n, u=unit: rep(u, n)))
    out.append(("markdown", "wide-table", lambda n: ("|a" * (n // 4) + "\n" + "|-" * (n // 4) + "\n|x|\n").encode()))
    out.append(("markdown", "nested-quote-lines", lambda n: "".join("> " * (i % 50) + "a\n" for i in range(n // 50)).encode()))
    out.append(("diff_parse", "files", lambda n: rep("diff --git a/x b/x\n@@ -1 +1 @@\n-a\n+b\n", n)))
    out.append(("diff_parse", "one-hunk", lambda n: hunk(rep("-a b c\n+a b d\n", n))))
    out.append(("diff_parse", "del-run", lambda n: hunk(rep("-x y z\n", n // 2) + rep("+x y w\n", n // 2))))
    out.append(("diff_parse", "hunks", lambda n: hunk(rep("@@ -1 +1 @@\n", n))))
    out.append(("diff_parse", "tabs", lambda n: hunk(b"+" + rep("\t", n) + b"\n")))
    out.append(("diff_parse", "controls", lambda n: hunk(b"+" + rep("\x1b[", n) + b"\n")))
    out.append(("diff_parse", "control-lines", lambda n: hunk(rep("+\x01\n", n))))
    out.append(("diff_parse", "path-b", lambda n: ("diff --git a/" + " b/x" * (n // 4) + "\n").encode()))
    out.append(("diff_parse", "path-same", lambda n: ("diff --git a/" + "x b/" * (n // 4) + "\n").encode()))
    out.append(("diff_parse", "header-at", lambda n: hunk(rep("@", n) + b"\n")))
    out.append(("diff_parse", "header-space", lambda n: hunk(b"@@" + rep(" ", n) + b"@@\n")))
    for ext in ["rs", "js", "ts", "py", "go", "swift", "c", "sh", "rb", "md", "html", "css", "yaml", "toml", "json", "sql", "vue", "xml", "zig", "lua"]:
        for name, unit in [("dq", "\""), ("sq", "'"), ("bq", "`"), ("open", "/*"), ("interp", "${"), ("lt", "<"), ("hash", "#"), ("raw", "r#\""),
                           ("slash", "\\"), ("word", "a"), ("paren", "("), ("fstr", "f\"{"), ("num", "1."), ("triple", "\"\"\""), ("tag", "<a b=\""), ("heredoc", "<<A ")]:
            out.append(("highlight", ext + "-" + name, lambda n, u=unit, e=ext: hunk(b"+" + rep(u, n // 10) + b"\n", "a." + e)))
            out.append(("highlight", ext + "-" + name + "-lines", lambda n, u=unit, e=ext: hunk(rep("+" + u + "\n", n // 4), "a." + e)))
    for name, unit in [("escapes", "\\u"), ("slashes", "\\"), ("del", "\x7f"), ("c1", "\u009b"), ("esc", "\\u001b")]:
        out.append(("strip_json", name, lambda n, u=unit: rep(u, n * 10)))
    for name, unit in [("esc", "\x1b"), ("osc", "\x1b]"), ("csi", "\x1b["), ("dcs", "\x1bP"), ("c1", "\u009b"), ("bidi", "\u202e")]:
        out.append(("strip_text", name, lambda n, u=unit: rep(u, n * 10)))
    for name, a, b in [("words", "a ", "b "), ("punct", ".", ","), ("same", "a", "a")]:
        out.append(("word_diff", name, lambda n, a=a, b=b: (a * (900 // len(a)) + "\n" + b * (900 // len(b)) + "\n").encode() * (n // 2000)))

    def prs(n, each, head="[", tail="]"):
        return (head + ",".join(each(i) for i in range(n)) + tail).encode()
    out.append(("list_decode", "rows", lambda n: prs(n // 100, lambda i: '{"number":%d,"title":"t"}' % i)))
    out.append(("list_decode", "unknown-keys", lambda n: prs(n // 10, lambda i: '"k%d":1' % i, "[{", "}]")))
    out.append(("list_decode", "requests", lambda n: prs(n // 10, lambda i: '{}', '[{"reviewRequests":{"nodes":[', ']}}]')))
    out.append(("list_decode", "long-title", lambda n: b'[{"title":"' + rep("\\n", n * 4) + b'"}]'))
    out.append(("list_decode", "amr", lambda n: prs(n // 10, lambda i: '1.5', '[{"autoMergeRequest":[', ']}]')))
    out.append(("list_decode", "as-arrays", lambda n: prs(n // 100, lambda i: '[%d,"t"]' % i)))
    out.append(("list_decode", "escaped-keys", lambda n: prs(n // 100, lambda i: '{"t\\u0069tle":"x"}')))
    out.append(("list_decode", "deep-skip", lambda n: b'[{"x":' + b"[" * (n * 2) + b"]" * (n * 2) + b"}]"))
    out.append(("filter_sort", "repos", lambda n: prs(n // 100, lambda i: '{"number":%d,"repository":{"name":"r%d","owner":{"login":"o%d"}}}' % (i, i * 7919 % 100003, i))))
    out.append(("filter_sort", "same-keys", lambda n: prs(n // 100, lambda i: '{"number":1,"title":"é","author":{"login":"a"}}')))
    out.append(("filter_sort", "long-title", lambda n: prs(20, lambda i: '{"number":%d,"title":"%s"}' % (i, "fix cach " * (n // 200)))))
    out.append(("filter_sort", "reviewers", lambda n: prs(3, lambda i: '{"reviews":{"nodes":[%s]}}' % ",".join('{"author":{"login":"u%d"}}' % j for j in range(n // 60)))))
    out.append(("detail_decode", "threads", lambda n: prs(n // 100, lambda i: '{"path":"p","comments":{"nodes":[{"body":"b"}]}}',
                                                          '{"data":{"repository":{"pullRequest":{"reviewThreads":{"nodes":[', ']}}}}}')))
    return out


def timed(binary, workload, path):
    """(ok, median ns of 3 runs or None, digest, stderr)."""
    try:
        p = subprocess.run([binary, workload, path, "3"], capture_output=True, timeout=20)
    except subprocess.TimeoutExpired:
        return "timeout", None, None, ""
    if p.returncode:
        clean = any(m in p.stderr for m in (b"utf-8 fixture", b"PR list", b"PR detail", b"bench-core: "))
        return "error" if clean else "crash", None, None, p.stderr[-200:].decode(errors="replace")
    j = json.loads(p.stdout)
    return "ok", j["ns_per_iter_median"], j["digest"], ""


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--blood", required=True)
    ap.add_argument("--only")
    ap.add_argument("--n", type=int, default=50000)
    ap.add_argument("--start", type=int, default=0)
    ap.add_argument("--seconds", type=float, default=50)
    a = ap.parse_args()
    todo = [s for s in shapes() if not a.only or s[0] == a.only]
    began, flagged, done = time.monotonic(), 0, a.start
    with tempfile.TemporaryDirectory() as tmp:
        path = os.path.join(tmp, "in")
        for workload, name, make in todo[a.start:]:
            if time.monotonic() - began > a.seconds:
                break
            done += 1
            res = []
            for k in (1, 2, 4):
                with open(path, "wb") as f:
                    f.write(make(a.n * k))
                res.append((timed(BASE, workload, path), timed(a.blood, workload, path)))
                if res[-1][1][0] in ("crash", "timeout") or res[-1][0][0] == "timeout":
                    break
            why = []
            for base, blood in res:
                if base[0] != blood[0]:
                    why.append("status %s/%s %s" % (base[0], blood[0], blood[3][:150]))
                elif base[2] != blood[2]:
                    why.append("output")
            ms = [(b[1] / 1e6 if b[1] is not None else None, r[1] / 1e6 if r[1] is not None else None) for b, r in res]
            if len(ms) == 3 and ms[2][1] and ms[0][1]:
                if ms[2][1] > 8 * ms[0][1] and ms[2][1] > 2:
                    why.append("growth")
                if ms[2][0] and ms[2][1] > 5 * ms[2][0] and ms[2][1] > 2:
                    why.append("slow")
            if why:
                flagged += 1
                print(workload, name, sorted(set(why)), "ms(base,blood)=", [tuple(None if v is None else round(v, 2) for v in m) for m in ms])
    print("shapes %d..%d of %d, flagged %d" % (a.start, done, len(todo), flagged))


if __name__ == "__main__":
    main()
