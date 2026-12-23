#!/usr/bin/env python3
"""Differential fuzzer for GitHub replies, cache files and arguments. Run run.sh first.

fuzz.py [--seed N] [--cases N] [--only MODE] [--work DIR]
"""
import argparse, json, os, random, re, shutil, subprocess, sys, tempfile

ap = argparse.ArgumentParser()
ap.add_argument("--seed", type=int, default=1)
ap.add_argument("--cases", type=int, default=2000)
ap.add_argument("--only")
ap.add_argument("--work", default="/tmp/bloodcore/replies")
ap.add_argument("--show", type=int, default=3)
opt = ap.parse_args()
R = random.Random(opt.seed)

CONTROLS = ["\x0c", "C:\\b \\f", "\x1b[31m", "\x1b]0;x\x07", "\x07", "\x00", "\x7f", "\u009b2J", "\u0085", "\r", "\t", "\n", "\x08"]
WORDS = ["fix", "é", "東京", "🚀", "a b", "\"q\"", "\\", "/", "org/repo", "", "MERGED", "OPEN", "\u2028", "&amp;", "<img src=x>"]
NASTY = [b'"\\ud800"', b'"\\udc00x"', b'"\\u001b[2J"', b'"\\u009b"', b'"\\u007F"', b'"\\u0000"', b'"\xff\xfe"',
         b'"a\x1bb"', b'"\\u001"', b'"\\x"', b'null', b'true', b'0', b'-0', b'-1', b'1.5', b'1e3', b'1e999',
         b'9223372036854775807', b'9223372036854775808', b'18446744073709551616', b'[]', b'{}', b'[null]',
         b'""', b'"5"', b'"2024-02-30T00:00:00Z"', b'"2024-01-02T03:04:05+05:30"', b'"0000-01-01T00:00:00Z"', b'NaN', b'01']

def text():
    out = []
    for _ in range(R.randint(0, 5)):
        out.append(R.choice(CONTROLS) if R.random() < 0.3 else R.choice(WORDS))
    return "".join(out)

def when():
    return "20%02d-%02d-%02dT%02d:%02d:%02dZ" % (R.randint(20, 30), R.randint(1, 12), R.randint(1, 28), R.randint(0, 23), R.randint(0, 59), R.randint(0, 59))

def maybe(x, p=0.15): return None if R.random() < p else x
def many(f, n=3): return [f() for _ in range(R.randint(0, n))]
def actor(): return maybe({"login": R.choice(["neo", "max", text()])})
def who(): return {"login": R.choice(["neo", "max", "", text()]), "name": maybe(text())}
def num(): return R.choice([0, 1, 2, 3, 42, R.randint(0, 100000)])

def row():
    return {"number": num(), "title": text(), "headRefName": text(), "headRefOid": "abc", "updatedAt": when(), "isDraft": R.random() < 0.3,
            "additions": num(), "deletions": num(), "author": actor(), "reviewDecision": maybe(R.choice(["APPROVED", text()])),
            "isInMergeQueue": R.random() < 0.2, "autoMergeRequest": maybe({"enabledAt": when()}),
            "reviewRequests": {"totalCount": num(), "nodes": many(lambda: {"requestedReviewer": maybe({"login": text(), "name": text()})})},
            "reviews": {"nodes": many(lambda: {"author": actor(), "state": text()})}}

def stub():
    return {"number": num(), "updatedAt": when(), "headRefOid": "abc", "title": text(), "headRefName": text(), "isDraft": False,
            "author": actor(), "repository": {"name": R.choice(["r", "s", text()]), "owner": {"login": R.choice(["o", text()])}}}

def comment():
    return {"author": actor(), "body": text(), "bodyHTML": text(), "createdAt": when(), "diffHunk": text()}

def detail():
    return {"title": text(), "body": text(), "bodyHTML": text(), "url": text(), "state": "OPEN", "isDraft": False, "createdAt": when(),
            "author": actor(), "baseRefName": "main", "headRefName": text(), "additions": num(), "deletions": num(), "changedFiles": num(),
            "reviewDecision": maybe(text()), "mergeable": text(), "id": "x", "isCrossRepository": False, "headRefOid": "abc",
            "updatedAt": when(), "mergeStateStatus": text(), "viewerCanMergeAsAdmin": False,
            "autoMergeRequest": maybe({"mergeMethod": text()}),
            "repository": {"mergeCommitAllowed": True, "squashMergeAllowed": False, "rebaseMergeAllowed": True, "viewerDefaultMergeMethod": "MERGE", "viewerPermission": text()},
            "baseRef": maybe({"rules": {"nodes": many(lambda: {"type": text(), "parameters": maybe({"allowedMergeMethods": many(text)})})},
                              "branchProtectionRule": maybe({"requiresLinearHistory": True})}),
            "labels": {"nodes": many(lambda: {"name": text(), "color": "fff"})},
            "assignees": {"nodes": many(lambda: {"login": text()})},
            "allCommits": {"nodes": many(lambda: {"commit": {"abbreviatedOid": text(), "messageHeadline": text(), "committedDate": when(),
                                                         "author": {"name": text(), "user": actor()}, "statusCheckRollup": maybe({"state": text()})}})},
            "reviewRequests": {"nodes": many(lambda: {"requestedReviewer": maybe({"login": text(), "name": text(), "slug": text()})})},
            "files": {"nodes": many(lambda: {"path": text(), "additions": num(), "deletions": num()})},
            "commits": {"totalCount": num(), "nodes": many(lambda: {"commit": {
                "checkSuites": {"nodes": many(lambda: {"conclusion": maybe(text()), "workflowRun": maybe({"databaseId": num(), "workflow": {"name": text()}})})},
                "statusCheckRollup": maybe({"state": text(), "contexts": {"nodes": many(lambda: {"__typename": "CheckRun", "name": text(), "conclusion": maybe(text()), "status": maybe(text()),
                                             "checkSuite": maybe({"workflowRun": maybe({"workflow": {"name": text()}})})})}})}}, 1)},
            "comments": {"nodes": many(comment)},
            "reviews": {"nodes": many(lambda: {"author": actor(), "state": text(), "body": text(), "bodyHTML": text(), "submittedAt": maybe(when())})},
            "reviewThreads": {"nodes": many(lambda: {"path": text(), "line": maybe(num()), "startLine": maybe(num()), "originalLine": maybe(num()), "diffSide": "RIGHT",
                                                   "isResolved": False, "isOutdated": True, "comments": {"nodes": many(comment)}})}}

def emit(v, rate, out):
    """JSON bytes, with each node possibly damaged."""
    if R.random() < rate:
        out.append(R.choice(NASTY))
        return
    if isinstance(v, dict):
        items = list(v.items())
        if R.random() < rate * 2 and items: items.pop(R.randrange(len(items)))
        if R.random() < rate and items: items.insert(R.randrange(len(items) + 1), R.choice(items))
        if R.random() < rate: items.insert(R.randrange(len(items) + 1), (text(), R.choice([1, [{}], "x"])))
        out.append(b"{")
        for i, (k, x) in enumerate(items):
            if i: out.append(b",")
            out.append(json.dumps(k).encode() + b":")
            emit(x, rate, out)
        out.append(b"}")
    elif isinstance(v, list):
        out.append(b"[")
        for i, x in enumerate(v):
            if i: out.append(b",")
            emit(x, rate, out)
        out.append(b"]")
    else:
        out.append(json.dumps(v, ensure_ascii=R.random() < 0.5).encode())

def damage(b):
    r = R.random()
    if r < 0.08: return b[:R.randrange(len(b) + 1)]
    if r < 0.12 and b:
        i = R.randrange(len(b))
        return b[:i] + bytes([R.randrange(256)]) + b[i + 1:]
    if r < 0.14: return b + R.choice([b"x", b" ", b"{}", b"]", b"\x1b"])
    if r < 0.15: return b"\xef\xbb\xbf" + b
    return b

def body(v, damaged=True):
    out = []
    rate = R.choice([0, 0, 0.005, 0.02, 0.1]) if damaged else 0
    emit(v, rate, out)
    b = b"".join(out)
    return damage(b) if damaged else b

def error_body():
    r = R.random()
    if r < 0.15: return b"<html>\x1b[2J bad gateway</html>"
    if r < 0.2: return b""
    v = {"message": text(), "errors": many(lambda: R.choice([{"message": text()}, {"code": "x"}, text(), {"message": None}])), "documentation_url": "x"}
    return body(v)

def envelope(data):
    v = {"data": data}
    if R.random() < 0.15: v["errors"] = many(lambda: {"message": R.choice([text(), ""]), "type": "X"}, 2)
    if R.random() < 0.05: v["data"] = None
    return v

def page(issue_count, more, cursor, n=3):
    return envelope({"search": {"issueCount": issue_count, "pageInfo": {"endCursor": cursor, "hasNextPage": more}, "nodes": many(stub, n)}})

NETWORK = ["detail", "batch", "search", "viewer", "people", "patch", "rest", "graphql", "sizes"]
CACHES = ["cmeta", "cpeople", "cprs", "cpr"]

def network(mode):
    status = R.choice([200] * 12 + [403, 404, 422, 500, 406])
    a = b = c = b""
    if status != 200 and R.random() < 0.7:
        a = b = c = error_body()
    elif mode == "detail":
        a = body(envelope({"repository": maybe({"pullRequest": maybe(detail())}, 0.05)}))
    elif mode == "batch":
        a = body(envelope({"p%d" % i: maybe({"pullRequest": maybe(row())}) for i in range(R.randint(0, 3))}))
    elif mode == "search":
        total = R.choice([0, 3, 6, 100])
        a = body(page(total, R.random() < 0.5, "c1"))
        b = body(page(total, False, None))
        c = body(page(total, False, None))
    elif mode == "viewer":
        a = body(envelope({"viewer": {"login": text(), "organizations": maybe({"nodes": many(lambda: {"login": text()})})}}))
    elif mode == "people":
        a = body(envelope({"repository": maybe({"assignableUsers": {"nodes": many(who)}, "pullRequest": maybe({"suggestedReviewers": many(lambda: {"reviewer": maybe(who())})})})}))
        b = body(envelope({"organization": maybe({"teams": {"nodes": many(lambda: {"slug": R.choice(["core", "", text()]), "name": text()})}, "membersWithRole": {"nodes": many(who)}})}))
    elif mode == "patch":
        a = R.choice(["diff --git a/x b/x\n", ""]).encode() + text().encode() + R.choice([b"", b"\xff", b"\x1b]0;y\x07"])
    elif mode == "sizes":
        size = lambda: maybe({"byteSize": R.choice([0, 5, num(), -1, 1.5, "7", None, 2**64 - 1, 2**64])}, 0.2)
        a = body(envelope({"repository": maybe({k: size() for k in ["b0", "h0", "b1", "h1"]}, 0.05)}))
    else:
        a = body(envelope({"x": text()})) if status == 200 else error_body()
    return {"status": str(status).encode(), "a": a, "b": b, "c": c}

def cache(mode):
    if mode == "cmeta":
        a = body({"orgs": many(text), "currentUser": text()})
    elif mode == "cpeople":
        a = body(many(lambda: {"id": text(), "name": text(), "team": R.random() < 0.5}))
    elif mode == "cprs":
        a = body(many(row))
    else:
        v = {"detail": detail(), "detailAt": maybe(when()), "patch": text(), "head": R.choice(["abc", "", text()])}
        for k in list(v):
            if R.random() < 0.15: del v[k]
        a = body(v)
    return {"a": a}

def arguments():
    owners, names = ["acme", "o", "umbrella"], ["api", "web-app", "Web_App", "sup", "é.rs"]
    def pr():
        return {"number": R.choice([1, 2, 12, 7]), "title": R.choice(["a:b", "x\\:y", text()]),
                "repository": {"name": R.choice(names), "owner": {"login": R.choice(owners)}}}
    bits = ["https://", "http://", "github.com/", "acme/", "api", "/pull/", "12", "#", "/", " ", "web app", "sup", ".git", ":", "git@",
            "0", "-1", "+3", "é", "99999999999999999999", "umbrella", "/files", "o", "", "?x=1", "ssh://", "wp"]
    def arg(): return "".join(R.choice(bits) for _ in range(R.randint(0, 5)))
    args = [arg() for _ in range(R.choice([1, 1, 1, 2, 2, 3]))]
    if R.random() < 0.3: args[-1] = R.choice(["12", "#2", "##7", "x"])
    return {"a": "\n".join(args).encode(), "b": json.dumps(many(pr, 6)).encode(),
            "c": "\n".join(R.sample(owners, R.choice([0, 1, 1, 2]))).encode()}

modes = [opt.only] if opt.only else NETWORK + CACHES + ["args"]
top = tempfile.mkdtemp(prefix="replies-")
cases = os.path.join(top, "cases")
os.makedirs(cases)
for i in range(opt.cases):
    mode = modes[i % len(modes)]
    case = arguments() if mode == "args" else cache(mode) if mode in CACHES else network(mode)
    case["mode"] = mode.encode()
    for k, v in case.items():
        open(f"{cases}/{i}.{k}", "wb").write(v)

# A `gh` that never answers, so no real token can be read.
os.makedirs(f"{top}/bin")
open(f"{top}/bin/gh", "w").write("#!/bin/sh\nexit 1\n")
os.chmod(f"{top}/bin/gh", 0o755)

def without_short_escapes(data):
    """The one intended difference: the frozen baseline keeps the `\\b` and `\\f` escapes. Its
    input gets a control escape it does drop, in the same place, so nothing else is excused."""
    return re.sub(rb"\\[\s\S]", lambda m: rb"\u0001" if m[0] in (rb"\b", rb"\f") else m[0], data)


def for_baseline(mode, ext, data):
    """Only where the core strips JSON controls: not patch text, meta or people files or
    arguments, and only the detail of a per-PR file."""
    if ext in ("status", "mode"):
        return data
    if (mode in NETWORK and mode != "patch") or mode == "cprs" or (mode == "args" and ext == "b"):
        return without_short_escapes(data)
    if mode == "cpr":
        start = data.find(b'"detail":')
        if start < 0:
            return data
        after = re.compile(rb',"(detailAt|patch|head)":').search(data, start)
        end = after.start() if after else len(data)
        return data[:start] + without_short_escapes(data[start:end]) + data[end:]
    return data

base_cases = os.path.join(top, "cases-baseline")
os.makedirs(base_cases)
for name in os.listdir(cases):
    i, ext = name.split(".")
    with open(f"{cases}/{name}", "rb") as src, open(f"{base_cases}/{name}", "wb") as dst:
        dst.write(for_baseline(modes[int(i) % len(modes)], ext, src.read()))

def run(name):
    env = {"PATH": f"{top}/bin:/usr/bin:/bin", "GH_TOKEN": "sup-bench-no-token", "GITHUB_TOKEN": "sup-bench-no-token"}
    for var, sub in [("HOME", "home"), ("XDG_CACHE_HOME", "cache"), ("XDG_CONFIG_HOME", "config"), ("GH_CONFIG_DIR", "gh")]:
        env[var] = f"{top}/{name}/{sub}"
        os.makedirs(env[var])
    out, at = {}, 0
    while at < opt.cases:
        try:
            p = subprocess.run([f"{opt.work}/harness-{name}", base_cases if name == "rust" else cases, str(at), str(opt.cases)], env=env, capture_output=True, timeout=120)
            stdout, why = p.stdout, "" if p.returncode == 0 else f"EXIT {p.returncode} " + p.stderr.decode("utf8", "replace")[:600]
        except subprocess.TimeoutExpired as e:
            stdout, why = e.stdout or b"", "TIMEOUT"
        cur, lines = None, []
        for line in stdout.decode("utf8", "replace").split("\n"):
            if line.startswith("#") and line[1:].split(" ")[0].isdigit():
                cur = int(line[1:].split(" ")[0])
                out[cur] = []
            elif cur is not None and line:
                out[cur].append(line)
        if not why:
            break
        if cur is None:
            sys.exit(f"{name}: {why}")
        out[cur].append(why)
        at = cur + 1
    return out

a, b = run("rust"), run("blood")
# serde's account of a bad reply has no counterpart: Blood says which parse failed.
DETAIL = re.compile(r'^ERR ".* at line \d+ column \d+"$')
def same(x, y):
    if len(x) != len(y): return False
    return all(p == q or (DETAIL.match(p) and q.startswith('ERR "failed to parse')) for p, q in zip(x, y))

def array_form(i):
    data = open(f"{cases}/{i}.a", "rb").read()
    return modes[i % len(modes)] == "cpr" and (data.startswith(b"[") or b'"detail":[' in data)

def bad_utf8(i):
    try:
        open(f"{cases}/{i}.a", "rb").read().decode()
        return False
    except UnicodeDecodeError:
        return modes[i % len(modes)] == "cpr"

diff = [i for i in range(opt.cases) if not same(a.get(i, []), b.get(i, []))]
# Known: Blood rejects a cache file with bad UTF-8 anywhere; the baseline's patch reader skips it.
# And a cache struct written as an array, which only the baseline reads.
known = [i for i in diff if bad_utf8(i) or array_form(i)]
diff = [i for i in diff if i not in known]
per = {}
for i in diff:
    per.setdefault(modes[i % len(modes)], []).append(i)
print(f"seed {opt.seed}: {opt.cases} cases, {len(diff)} differ, {len(known)} known cache-file cases")
for mode, ids in per.items():
    print(f"== {mode}: {len(ids)}")
    for i in ids[:opt.show]:
        x, y = a.get(i, []), b.get(i, [])
        k = next((k for k in range(min(len(x), len(y))) if x[k] != y[k]), min(len(x), len(y)))
        print(f"  case {i}\n    rust : {x[k:k + 2]!r:.400}\n    blood: {y[k:k + 2]!r:.400}")
        for ext in ["status", "a", "b"]:
            p = f"{cases}/{i}.{ext}"
            if os.path.exists(p): print(f"    {ext}: {open(p, 'rb').read()[:260]!r}")
if diff:
    print("kept", top)
else:
    shutil.rmtree(top)
