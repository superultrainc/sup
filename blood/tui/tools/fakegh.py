#!/usr/bin/env python3
"""A fake GitHub on 127.0.0.1 for SUP_API_BASE: sample or hostile data, every request logged.

    python3 -I fakegh.py --log LOG [--hostile] [--delay S] [--fail ROUTE]... [--port-file F]

Nothing here talks to the network. The log has one JSON object per request; the
Authorization header is recorded only as whether it is the test token.
"""
import argparse, base64, hashlib, io, json, os, re, struct, sys, tarfile, time, zlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.normpath(os.path.join(HERE, "../../../.."))
ap = argparse.ArgumentParser()
ap.add_argument("--log", required=True)
ap.add_argument("--hostile", action="store_true")
ap.add_argument("--delay", type=float, default=0.0, help="seconds before answering a write")
ap.add_argument("--fail", action="append", default=[], help="substring of 'METHOD path query' to answer with 500")
ap.add_argument("--port-file")
ap.add_argument("--release", help="directory holding latest.json and assets")
ap.add_argument("--device", default="authorized", help="device flow outcome")
ap.add_argument("--expired", action="store_true", help="answer every graphql request with 401")
ap.add_argument("--inject", choices=("raw", "clean"), help="erase sequences in the sample data; clean is the same text without their control characters")
ap.add_argument("--json", default="lower", choices=("lower", "upper", "utf8"), help="how the replies spell those characters")
ap.add_argument("--images", action="store_true", help="PR 1428 gets pictures and a binary file")
args = ap.parse_args()


def png(w, h):
    raw = b"".join(b"\x00" + bytes(v for x in range(w) for v in (x % 256, y % 256, 160)) for y in range(h))

    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b"")


def gif():
    """Two 2x2 frames, black then white, 100 ms each."""
    def frame(c):
        codes = [4, c, c, 4, c, c, 5]
        bits = sum(code << (3 * i) for i, code in enumerate(codes))
        data = bits.to_bytes(3, "little")
        return b"\x21\xf9\x04\x00\x0a\x00\x00\x00" + b"\x2c" + struct.pack("<HHHHB", 0, 0, 2, 2, 0) + b"\x02" + bytes([len(data)]) + data + b"\x00"

    return b"GIF89a" + struct.pack("<HHBBB", 2, 2, 0x80, 0, 0) + b"\x00\x00\x00\xff\xff\xff" + frame(0) + frame(1) + b"\x3b"


ASSETS = {"shot": png(300, 120), "anim": gif(), "bad": b"not an image"}

demo = json.load(open(os.path.join(ROOT, "blood/core/testdata/demo.json")))
rows = [e["pr"] for e in demo["prs"]]
details = {}
patches = {}
for e in demo["prs"]:
    p = e["pr"]
    key = (p["repository"]["owner"]["login"], p["repository"]["name"], p["number"])
    details[key] = e["detail"]
    patches[key] = e["patch"]

if args.hostile:
    fx = os.path.join(ROOT, "bench/fixtures")
    rows = json.load(open(os.path.join(fx, "list_hostile.json")))
    detail = json.load(open(os.path.join(fx, "detail_hostile.json")))["data"]["repository"]["pullRequest"]
    patch = open(os.path.join(fx, "diff_hostile.patch"), "rb").read().decode("utf-8", "surrogateescape")
    details, patches = {}, {}
    for p in rows:
        key = (p["repository"]["owner"]["login"], p["repository"]["name"], p["number"])
        details[key], patches[key] = detail, patch

if args.images:
    for key in list(details):
        if key[2] != 1428:
            continue
        base = "https://github.com/user-attachments/assets/"
        d = dict(details[key])
        d["body"] = "Shot:\n\n![shot](%sshot)\n\nBroken:\n\n![gone](%sgone)\n\n![anim](%sanim)\n\n![bad](%sbad)\n" % (base, base, base, base)
        details[key] = d
        patches[key] += "diff --git a/art/logo.bin b/art/logo.bin\nindex 1111111..2222222 100644\nBinary files a/art/logo.bin and b/art/logo.bin differ\n"

# What a renderer of our own also writes, so a leaked one would look like its own.
ERASES = ("\x1b[K", "\x1b[0K", "\x1b[1K", "\x1b[2K", "\x1b[J", "\x9bK", "\x1b[2J", "\x1b[31m", "\x1b[5;5H")


def injected(text, n):
    """`text` ending in an erase, with another one in front of a marker nothing else has."""
    out = "%s %smq%02d%s" % (text, ERASES[n % len(ERASES)], n, ERASES[(n + 1) % len(ERASES)])
    return out if args.inject == "raw" else out.replace("\x1b", "").replace("\x9b", "")


count = [0]


def inject(text):
    count[0] += 1
    return injected(text, count[0])


def inject_into(v):
    """Every piece of prose in a reply, at the end of each of its lines."""
    if isinstance(v, list):
        return [inject_into(x) for x in v]
    if not isinstance(v, dict):
        return v
    out = {}
    for k, x in v.items():
        if isinstance(x, str) and k in ("title", "messageHeadline", "headRefName", "baseRefName", "context", "diffHunk"):
            out[k] = inject(x)
        elif isinstance(x, str) and k == "body":
            out[k] = "\n".join(inject(l) if l.strip() and not l.startswith("```") else l for l in x.split("\n"))
        elif isinstance(x, str) and k == "name" and ("status" in v or "conclusion" in v):
            out[k] = inject(x)
        else:
            out[k] = inject_into(x)
    return out


def inject_patch(patch):
    out = []
    for i, l in enumerate(patch.split("\n")):
        if l.startswith(("+++", "---", "diff --git", "index ")) or not l:
            out.append(l)
        elif l.startswith("@@"):
            out.append(inject(l))
        else:
            out.append(inject(l) if i % 3 == 0 else l)
    return "\n".join(out)


if args.inject:
    rows = inject_into(rows)
    details = {k: inject_into(v) for k, v in details.items()}
    patches = {k: inject_patch(v) for k, v in patches.items()}

# Every kind of byte that could take over a terminal.
NASTY = "boom\x1b[K\x1b[0K\x1b[1K\x1b[2K\x1b[J\x9bK \x1b]0;pwn\x07\x1b[2J\x1b[31m\x9b31m\x9d0;x\x9c\x08\x0c\x0b\x7f\rover\nline\x1bP1;2q\x1b\\ end"
if args.inject:
    NASTY = injected("boom", 0)

by_key = {(p["repository"]["owner"]["login"], p["repository"]["name"], p["number"]): p for p in rows}
ORG = "kestrel-labs"


def graphql(q):
    if q.lstrip().startswith("mutation"):
        return {"data": {"ok": {"clientMutationId": None}}}
    if "viewer {" in q and "organizations" in q:
        return {"data": {"viewer": {"login": "mchen-dev", "organizations": {"nodes": [{"login": ORG}]}}}}
    if "byteSize" in q:
        return {"data": {"repository": {"b0": {"byteSize": 2048}, "h0": {"byteSize": 4096}}}}
    if "search(query:" in q:
        query = json.loads(re.search(r'search\(query: ("(?:\\.|[^"\\])*")', q).group(1))
        found = rows if query.startswith(("org:", "involves:")) else []
        keys = ("number", "updatedAt", "headRefOid", "title", "headRefName", "isDraft", "author", "repository")
        nodes = [{k: p.get(k) for k in keys} for p in found]
        return {"data": {"search": {"issueCount": len(nodes), "pageInfo": {"endCursor": "", "hasNextPage": False}, "nodes": nodes}}}
    batch = re.findall(r'(p\d+): repository\(owner: "([^"]*)", name: "([^"]*)"\) \{ pullRequest\(number: (\d+)\)', q)
    if batch:
        return {"data": {a: {"pullRequest": by_key.get((o, n, int(k)))} for a, o, n, k in batch}}
    if "assignableUsers" in q:
        nasty = [("evil" + NASTY, NASTY)] if args.hostile else []
        people = [{"login": l, "name": n} for l, n in nasty + [("aparker", "Alex Parker"), ("tnguyen-eng", "Thanh Nguyen"), ("dwalsh", "Declan Walsh")]]
        return {"data": {"repository": {"assignableUsers": {"nodes": people}, "pullRequest": {"suggestedReviewers": [{"reviewer": people[0]}]}}}}
    if "membersWithRole" in q:
        return {"data": {"organization": {"teams": {"nodes": [{"slug": "infra", "name": "Infra"}]}, "membersWithRole": {"nodes": []}}}}
    m = re.search(r'owner: "([^"]*)", name: "([^"]*)".*?pullRequest\(number: (\d+)\)', q, re.S)
    if m:
        d = details.get((m.group(1), m.group(2), int(m.group(3))))
        if d is not None:
            d = dict(d)
            d.setdefault("id", "PR_test")
        return {"data": {"repository": {"pullRequest": d}}}
    return {"data": {}}


class H(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *a):
        pass

    def reply(self, status, body, ctype="application/json"):
        if not isinstance(body, bytes):
            body = json.dumps(body, ensure_ascii=args.json != "utf8")
            if args.json == "upper":
                body = body.replace("\\u001b", "\\u001B").replace("\\u009b", "\\u009B")
            body = body.encode()
        self.send_response(status)
        self.send_header("Content-Type", ctype)
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Connection", "close")
        self.end_headers()
        self.wfile.write(body)

    def handle_any(self):
        n = int(self.headers.get("Content-Length") or 0)
        body = self.rfile.read(n).decode("utf-8", "replace") if n else ""
        path = self.path
        auth = self.headers.get("Authorization")
        q = ""
        if path == "/graphql":
            q = json.loads(body).get("query", "")
        write = q.lstrip().startswith("mutation") or (self.command != "GET" and path != "/graphql")
        entry = {"method": self.command, "path": path, "body": body, "write": write,
                 "auth": None if auth is None else auth == "Bearer test-token"}
        if write and args.delay:
            time.sleep(args.delay)
        line = "%s %s %s" % (self.command, path, q)
        failed = any(f in line for f in args.fail)
        with open(args.log, "a") as f:
            f.write(json.dumps(dict(entry, failed=failed)) + "\n")
        if failed:
            if (args.hostile or args.inject) and path == "/graphql" and "gqlerror" in args.fail:
                return self.reply(200, {"errors": [{"message": NASTY}]})
            if args.inject:
                # Not JSON: the error shows the body as it came, so this carries the bytes themselves.
                return self.reply(500, NASTY.encode(), "text/plain")
            return self.reply(500, {"message": NASTY if args.hostile else "injected failure"})
        if path == "/graphql":
            if args.expired:
                return self.reply(401, {"message": "Bad credentials"})
            return self.reply(200, graphql(q))
        m = re.match(r"/repos/([^/]+)/([^/]+)/pulls/(\d+)$", path)
        if m and self.command == "GET":
            patch = patches.get((m.group(1), m.group(2), int(m.group(3))), "")
            return self.reply(200, patch.encode("utf-8", "surrogateescape"), "text/plain")
        if path.startswith("/user-attachments/assets/"):
            name = path.rsplit("/", 1)[1]
            if name in ASSETS:
                return self.reply(200, ASSETS[name], "application/octet-stream")
            return self.reply(404, {"message": "Not Found"})
        if path == "/login/device/code":
            return self.reply(200, {"device_code": "dev123", "user_code": "WDJB-MJHT", "verification_uri": "https://github.com/login/device", "expires_in": 900, "interval": 1})
        if path == "/login/oauth/access_token":
            if args.device == "authorized":
                return self.reply(200, {"access_token": "test-token"})
            return self.reply(200, {"error": args.device})
        if path.startswith("/user/starred/"):
            return self.reply(204 if self.command == "PUT" else 404, b"")
        if path.endswith("/issues") and self.command == "POST":
            return self.reply(201, {"number": 42, "html_url": "https://github.com/superultrainc/sup/issues/42"})
        if args.release and "/releases/" in path:
            name = path.rsplit("/", 1)[1]
            file = os.path.join(args.release, "latest.json" if name == "latest" else name)
            if os.path.isfile(file):
                return self.reply(200, open(file, "rb").read(), "application/octet-stream")
            return self.reply(404, {"message": "Not Found"})
        if self.command != "GET":
            return self.reply(200, {})
        return self.reply(404, {"message": "Not Found"})

    do_GET = do_POST = do_PUT = do_PATCH = do_DELETE = handle_any


# The default backlog of 5 resets an app that opens many connections at once.
ThreadingHTTPServer.request_queue_size = 128
srv = ThreadingHTTPServer(("127.0.0.1", 0), H)
if args.port_file:
    with open(args.port_file + ".tmp", "w") as f:
        f.write(str(srv.server_address[1]))
    os.replace(args.port_file + ".tmp", args.port_file)
srv.serve_forever()
