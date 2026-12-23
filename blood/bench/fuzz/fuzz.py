"""Differential fuzzer for `bench-core --dump`: baseline vs rust vs blood.

    nice python3 -I fuzz.py --seed 1 --seconds 50 [--only WORKLOAD]

A case is determined by (seed, index). Differing inputs are saved under --out.
"""
import argparse, concurrent.futures, glob, hashlib, json, os, random, re, subprocess, tempfile, time

HERE = os.path.dirname(os.path.abspath(__file__))
RACE = os.path.abspath(os.path.join(HERE, "../../../.."))
REAL = "/tmp/sup-rust-tui/judge"
BINS = {
    "base": RACE + "/bench/bin/bench-core-baseline",
    "rust": RACE + "/bin/rust/bench-core",
    "blood": RACE + "/bin/blood/bench-core",
}
# Messages the baseline harness prints for input it rejects on purpose.
CLEAN = (b"utf-8 fixture", b"PR list", b"PR detail", b"bench-core: ")

SPICE = [
    "\x00", "\x01", "\x07", "\x08", "\x0b", "\x0c", "\r", "\x1b", "\x1b[31m", "\x1b]0;t\x07", "\x7f", "\x80", "\x85", "\x9b", "\x9f",
    "\u00a0", "\u1680", "\u2000", "\u2028", "\u2029", "\u202f", "\u205f", "\u3000", "\u200b", "\u200d", "\u200e", "\u202a", "\u202e",
    "\u2066", "\u2069", "\ufeff", "\ufffd", "\u0130", "\u212a", "\u00df", "\u1e9e", "\u03a3", "\u039f\u03a3", "\u0301", "\U0001f600", "\U000e0041",
    "\t", "  ", "\n", "\n\n", "`", "``", "```", "~~~", "*", "**", "_", "__", "~~", "[", "]", "(", ")", "](", "![", "<", ">", "</", "-->", "<!--",
    "|", "\\", "#", "# ", "> ", "- ", "+ ", "1. ", "- [ ] ", "- [x] ", "---", "===", ":--", "&amp;", "&#", "&#x110000;", "&#99999999999;", "&lt;",
    "<img src=\"http://x/a.png\" width=\"99999999999999999999\">", "<details><summary>", "</details>", "<br/>", "http://a.b/c.png", "![a](", "[a]: ",
    "\"", "'", "@@", "/*", "*/", "//", "r#\"", "\"\"\"", "${", "`${", "=>", "0x", "1e999", "99999999999999999999", "4294967295", "18446744073709551615", "-1",
    "diff --git a/x b/x\n", "@@ -1 +1 @@\n", "Binary files a and b differ\n", "rename from a\n", "--- /dev/null\n", "+++ b/x.rs\n",
]
BAD_UTF8 = [b"\xff", b"\xfe", b"\xc0\xaf", b"\xc2", b"\xe2\x80", b"\xed\xa0\x80", b"\xf4\x90\x80\x80", b"\xf0\x9f", b"\x80", b"\xbf"]
NUMS = [0, 1, -1, 2**31, 2**32 - 1, 2**32, 2**63 - 1, 2**63, 2**64 - 1, 2**64, 10**30, -2**63, -2**63 - 1, 9007199254740993]
RAWNUMS = ["1e999", "1.5", "-0", "-0.0", "1e3", "1E+2", "00", "01", "1.", ".5", "+1", "NaN", "Infinity", "0x10", "2147483648.0"]
EXTS = ["rs", "ts", "tsx", "js", "jsx", "py", "go", "swift", "c", "h", "cpp", "java", "kt", "rb", "sh", "zsh", "json", "yaml", "yml", "toml",
        "md", "css", "scss", "html", "xml", "sql", "blood", "zig", "lua", "php", "cs", "m", "mm", "ex", "hs", "ml", "scala", "dart", "vue",
        "svelte", "tf", "nix", "proto", "graphql", "dockerfile", "lock", "svg", "min.js", "pbxproj", "snap", "txt", ""]
NAMES = ["Makefile", "Dockerfile", "package-lock.json", "Cargo.lock", "go.sum", "yarn.lock", ".gitignore", "a b/c.rs", "dist/x.js",
         "vendor/x.go", "x.generated.ts", "\"q\\303\\251.rs\"", "a/ b/ b/ b/.rs", "é.rs", "X.RS"]


def rd(path):
    with open(path, "rb") as f:
        return f.read()


def seeds(pattern):
    out = [rd(p) for p in sorted(glob.glob(RACE + "/bench/fixtures/" + pattern))]
    return out


def load():
    s = {
        "patch": seeds("diff_*.patch"),
        "md": seeds("md_*.md"),
        "list": [json.loads(b) for b in seeds("list_*.json")],
        "detail": [json.loads(b) for b in seeds("detail_*.json")],
        "pairs": seeds("pairs.txt"),
        "text": seeds("hostile.txt"),
    }
    for name, key in (("real.patch", "patch"), ("real.md", "md")):
        if os.path.exists(os.path.join(REAL, name)):
            s[key].append(rd(os.path.join(REAL, name)))
    return s


def junk(r, n=8):
    words = ["fix", "cache", "the", "a", "é", "x1", "foo_bar", "if", "fn", "return", "\"s\"", "0", "=", "+", "-", ".", ",", ";", "{", "}", " ", " "]
    out = []
    for _ in range(r.randint(0, n)):
        out.append(r.choice(SPICE) if r.random() < 0.35 else r.choice(words))
    return "".join(out)


def window(r, data, limit):
    """A random run of whole lines, so most cases stay small and fast."""
    lines = data.split(b"\n")
    if len(lines) <= limit or r.random() < 0.02:
        return data
    n = r.randint(1, limit)
    at = 0 if r.random() < 0.3 else r.randrange(len(lines) - n)
    return b"\n".join(lines[at:at + n]) + b"\n"


def mutate_bytes(r, data, rounds):
    d = bytearray(data)
    for _ in range(rounds):
        op = r.randrange(14)
        at = r.randrange(len(d) + 1)
        span = r.choice([1, 2, 8, 64, 512])
        if op == 0:
            del d[at:]
        elif op == 1:
            del d[at:at + span]
        elif op == 2:
            d[at:at] = d[at:at + span] * r.choice([1, 2, 5, 40])
        elif op == 3:
            d[at:at] = r.choice(BAD_UTF8)
        elif op in (4, 5, 6):
            d[at:at] = r.choice(SPICE).encode() * r.choice([1, 1, 1, 2, 3, 50])
        elif op == 7 and d:
            d[at % len(d)] = r.randrange(256)
        elif op == 8:
            d = bytearray(bytes(d).replace(b"\n", b"\r\n"))
        elif op == 9:
            while d[-1:] in (b"\n", b"\r"):
                del d[-1]
        elif op == 10:
            unit = r.choice([b"a", b"a ", b"*", b"[", b"`", b"<", b">", b"(", b"|", b"_ ", b"- ", b"\"", b"\\", "é".encode(), b"a.b("])
            d[at:at] = unit * r.choice([200, 999, 1000, 1001, 5000, 70000])
        elif op == 11:
            d[at:at] = junk(r, 20).encode()
        elif op == 12:
            lines = bytes(d).split(b"\n")
            r.shuffle(lines) if r.random() < 0.3 else lines.insert(r.randrange(len(lines) + 1), r.choice(lines))
            d = bytearray(b"\n".join(lines))
        else:
            d[at:at] = b"\n" + junk(r).encode() + b"\n"
    return bytes(d)


def gen_range(r):
    def n():
        return r.choice(["0", "1", "2", "7", "4294967295", "4294967296", "18446744073709551615", "99999999999999999999", "-1", "+3", "", "x", "07", " ", "1.0"])
    return n() + ("," + n() if r.random() < 0.7 else "") + (",9" if r.random() < 0.05 else "")


def gen_patch(r):
    out = []
    for _ in range(r.randint(1, 4)):
        if r.random() < 0.6:
            name = r.choice(NAMES)
        else:
            name = "src/f%d.%s" % (r.randrange(5), r.choice(EXTS))
        other = name if r.random() < 0.8 else r.choice(NAMES)
        if r.random() < 0.92:
            out.append(r.choice(["diff --git a/%s b/%s" % (name, other), "diff --git %s %s" % (name, other), "diff --git a/%s" % name, "diff --git "]) if r.random() < 0.1 else "diff --git a/%s b/%s" % (name, other))
        for _ in range(r.randrange(3)):
            out.append(r.choice(["new file mode 100644", "deleted file mode 1", "rename from " + name, "rename to " + other, "index 1..2 100644",
                                 "Binary files a b differ", "GIT binary patch", "similarity index 5%", "old mode 1"]))
        if r.random() < 0.9:
            out.append("--- " + r.choice(["a/" + name, "/dev/null", name, ""]))
            out.append("+++ " + r.choice(["b/" + other, "/dev/null", other, ""]))
        for _ in range(r.randint(0, 3)):
            sep = r.choice([" ", " ", " ", "\t", "  ", "\u00a0", "\u2003"])
            out.append("@@" + sep + "-" + gen_range(r) + sep + "+" + gen_range(r) + sep + r.choice(["@@", "@@ fn main() {", "@@@", "", "@@ " + junk(r)]) if r.random() < 0.4
                       else "@@ -%d,%d +%d,%d @@ %s" % (r.randrange(99), r.randrange(9), r.randrange(99), r.randrange(9), junk(r)))
            base = None
            for _ in range(r.randint(0, 12)):
                k = r.choice(["-", "+", " ", "-", "+", "", "\\", "@", "d"])
                if base is None or r.random() < 0.3:
                    base = junk(r, r.choice([4, 12, 30]))
                    body = base
                else:
                    body = base.replace(r.choice("aeio \""), junk(r, 3), 1) if r.random() < 0.8 else junk(r)
                if r.random() < 0.02:
                    body = r.choice(["x", "a ", "é"]) * r.choice([499, 500, 1000, 1001])
                out.append(k + body)
    return mutate_bytes(r, "\n".join(out).encode() + (b"\n" if r.random() < 0.8 else b""), r.choice([0, 0, 0, 1, 2]))


def gen_md(r):
    out = []
    for _ in range(r.randint(1, 20)):
        pre = r.choice(["", "", "", "# ", "###### ", "####### ", "> ", "> > ", "- ", "  - ", "\t- ", "* ", "1. ", "99999999999999999999. ", "- [ ] ", "- [x] ", "    ",
                        "```", "```rs", "~~~", "|", "| ", "<", "<!--", "![", "[", "<details>", "</details>", "<summary>", "<img ", "<a href=", "---", "***"])
        line = pre + junk(r, r.choice([3, 10, 30]))
        if pre.startswith("|"):
            line += "|" + junk(r) + "|" * r.randrange(3)
            if r.random() < 0.6:
                line += "\n|" + r.choice(["---|---", ":-:|--:|", "-|", "|", " - | - "])
        out.append(line)
    if r.random() < 0.1:
        opener = r.choice(["[", "![", "*", "**", "_", "`", "(", "<", "> ", "- ", "[](", "<a>", "<details>"])
        out.append(opener * r.choice([50, 500, 3000]) + junk(r))
    return mutate_bytes(r, "\n".join(out).encode() + b"\n", r.choice([0, 0, 1, 2]))


def gen_time(r):
    """RFC 3339 and the relaxed forms chrono also takes."""
    def sp():
        return r.choice(["", "", "", " ", "  ", "\t", "\u00a0", "\u3000", "x"])

    def num(v, w):
        return r.choice(["%0*d" % (w, v), "%0*d" % (w, v), str(v), "0%0*d" % (w, v), ""])
    year = r.choice(["2026", "2000", "1900", "2100", "1969", "1678", "2262", "26", "+2026", "-0001", "+10000", "02026", "9999", "0000"])
    off = r.choice(["Z", "z", "UTC", "utc", "+00:00", "-05:30", "+0100", "+01 00", "+01::00", "\u221201:00", "+24:00", "+23:59", "-99:00", "+01:60", "+1:00", "+01", ""])
    frac = r.choice(["", "", ".5", ".123", ".123456789", ".1234567891111", ".", ",5"])
    return (sp() + year + sp() + "-" + sp() + num(r.randrange(0, 14), 2) + sp() + "-" + sp() + num(r.choice([0, 1, 28, 29, 30, 31, 32]), 2)
            + r.choice(["T", "T", "t", " ", "_", ""]) + sp() + num(r.choice([0, 12, 23, 24]), 2) + sp() + ":" + sp() + num(r.choice([0, 59, 60]), 2)
            + sp() + ":" + sp() + num(r.choice([0, 30, 59, 60, 61]), 2) + frac + sp() + off + sp())


class Raw(str):
    """A JSON token written as is."""


class Dup(list):
    """An object as key/value pairs, so keys can repeat."""


def enc(v, r, ascii_p):
    if isinstance(v, Raw):
        return str(v)
    if isinstance(v, Dup):
        return "{" + ",".join(enc_key(k, r, ascii_p) + ":" + enc(x, r, ascii_p) for k, x in v) + "}"
    if isinstance(v, dict):
        return "{" + ",".join(enc_key(k, r, ascii_p) + ":" + enc(x, r, ascii_p) for k, x in v.items()) + "}"
    if isinstance(v, list):
        return "[" + ",".join(enc(x, r, ascii_p) for x in v) + "]"
    if isinstance(v, str):
        if any("\ud800" <= c <= "\udfff" for c in v):
            return json.dumps(v)
        return json.dumps(v, ensure_ascii=r.random() < ascii_p)
    return json.dumps(v)


def enc_key(k, r, ascii_p):
    if k and k.isascii() and k.isalnum() and r.random() < 0.002:
        i = r.randrange(len(k))
        return '"' + k[:i] + "\\u%04x" % ord(k[i]) + k[i + 1:] + '"'
    return enc(k, r, ascii_p)


def paths(v, at=()):
    yield at, v
    if isinstance(v, dict):
        for k, x in v.items():
            yield from paths(x, at + (k,))
    elif isinstance(v, list) and not isinstance(v, Dup):
        for i, x in enumerate(v):
            yield from paths(x, at + (i,))


def put(root, at, value):
    if not at:
        return value
    node = root
    for k in at[:-1]:
        node = node[k]
    node[at[-1]] = value
    return root


def rand_string(r):
    pick = r.randrange(10)
    if pick == 0:
        return r.choice(["\ud800", "\udc00", "a\ud800b", "\ud800\ud800", "\udfff\ud800", "\ud83d\ude00"])
    if pick == 1:
        return r.choice(["", " ", "OPEN", "CLOSED", "MERGED", "APPROVED", "SUCCESS", "FAILURE", "nope", "2026-01-02T03:04:05Z", "2026-13-99T99:99:99Z",
                         "0000-01-01T00:00:00Z", "9999-12-31T23:59:59+23:59", "-0001-01-01T00:00:00Z", "99999999999-01-01T00:00:00Z", "2026-01-02T03:04:05.123456789123-07:00",
                         "2026-01-02 03:04:05z", "1970-01-01T00:00:00-00:00", "2024-02-29T00:00:00Z", "2023-02-29T00:00:00Z"])
    if pick == 2:
        return r.choice(["a", "é", "Ω"]) * r.choice([80, 1000, 70000])
    return junk(r, 10)


def rand_value(r, depth=0):
    pick = r.randrange(9)
    if pick == 0:
        return None
    if pick == 1:
        return r.choice([True, False])
    if pick == 2:
        return r.choice(NUMS)
    if pick == 3:
        return Raw(r.choice(RAWNUMS))
    if pick == 4:
        n = r.choice([1, 100, 126, 127, 128, 129, 1000, 100000])
        o, c = r.choice([("[", "]"), ("{\"a\":", "}")])
        return Raw(o * n + "0" + c * n)
    if pick == 5 and depth < 2:
        return [rand_value(r, depth + 1) for _ in range(r.randrange(3))]
    if pick == 6 and depth < 2:
        return {r.choice(["a", "login", "nodes", "name", "totalCount", "state"]): rand_value(r, depth + 1) for _ in range(r.randrange(3))}
    return rand_string(r)


def mutate_json(r, doc):
    doc = json.loads(json.dumps(doc))
    # Keep lists short, so a case runs fast and a mutation is likely to matter.
    for _, v in list(paths(doc)):
        if isinstance(v, list) and len(v) > 3:
            keep = r.sample(range(len(v)), r.randint(1, 3))
            v[:] = [v[i] for i in sorted(keep)]
    for _ in range(r.choice([0, 1, 1, 1, 2, 3, 6])):
        all_ = list(paths(doc))
        at, v = r.choice(all_)
        op = r.randrange(10)
        if op == 8 and isinstance(v, dict):
            # A struct written as an array, which serde also reads.
            values = list(v.values())
            doc = put(doc, at, values[:r.randint(0, len(values))] if r.random() < 0.8 else values + [None])
            continue
        if op == 9:
            times = [a for a, x in all_ if isinstance(x, str) and x[:2] == "20" and "T" in x]
            if times:
                doc = put(doc, r.choice(times), gen_time(r))
                continue
        if op == 0 and isinstance(v, dict) and v:
            del v[r.choice(list(v))]
        elif op == 1 and isinstance(v, dict) and v:
            pairs = list(v.items())
            k, x = r.choice(pairs)
            pairs.insert(r.randrange(len(pairs) + 1), (k, x if r.random() < 0.5 else rand_value(r)))
            doc = put(doc, at, Dup(pairs))
            break
        elif op == 2 and isinstance(v, dict):
            v[r.choice(["zz", "__typename", "a" * 300, "\u0000", "number ", "Number", "nodes", "login"])] = rand_value(r)
        elif op == 3 and isinstance(v, str):
            doc = put(doc, at, rand_string(r))
        elif op == 4 and isinstance(v, (int, float)):
            doc = put(doc, at, r.choice(NUMS) if r.random() < 0.6 else Raw(r.choice(RAWNUMS)))
        elif op == 5 and isinstance(v, list) and v:
            v.append(r.choice(v))
        else:
            doc = put(doc, at, rand_value(r))
    text = enc(doc, r, r.choice([0.0, 0.0, 0.5, 1.0])).encode("utf-8", "surrogatepass")
    if r.random() < 0.1:
        text = text.replace(b",", b",\r\n ").replace(b":", b" : ")
    if r.random() < 0.2:
        text = mutate_bytes(r, text, r.choice([1, 1, 2]))
    return text


WORKLOADS = ["list_decode", "detail_decode", "diff_parse", "highlight", "word_diff", "markdown", "filter_sort", "strip_text", "strip_json"]
WEIGHTS = [15, 15, 14, 14, 10, 16, 6, 4, 6]


def case(r, s, workload):
    if workload in ("list_decode", "filter_sort"):
        return mutate_json(r, r.choice(s["list"]))
    if workload == "detail_decode":
        return mutate_json(r, r.choice(s["detail"]))
    if workload == "strip_json":
        if r.random() < 0.5:
            bits = ["a", "\"", "\\", "\\\\", "u", "001b", "007f", "009b", "0000", "000a", "0009", "000d", "00", "1B", "\\b", "\\f", "b", "f", "\\u", "\x7f", "\u009b", "\u0085", "é", " " * 31]
            return mutate_bytes(r, "".join(r.choice(bits) for _ in range(r.randint(0, 60))).encode(), r.choice([0, 0, 1]))
        return mutate_json(r, r.choice(s["list"] + s["detail"]))
    if workload in ("diff_parse", "highlight"):
        if r.random() < 0.004:
            # Past the size where the parser splits its work over threads.
            parts = []
            while sum(map(len, parts)) < 140000:
                parts.append(gen_patch(r) * r.choice([1, 8, 64]) + r.choice([b"", b"\n", b"\n\n", b"\r\n"]))
            return b"".join(parts)
        if r.random() < 0.6:
            return gen_patch(r)
        data = window(r, r.choice(s["patch"]), r.choice([20, 100, 400]))
        if r.random() < 0.3:
            # Same content under another name, to reach every highlighter.
            name = ("src/x." + r.choice(EXTS)).encode()
            data = b"\n".join(b"diff --git a/" + name + b" b/" + name if l.startswith(b"diff --git ") else l for l in data.split(b"\n"))
        return mutate_bytes(r, data, r.choice([1, 2, 3, 6]))
    if workload == "markdown":
        if r.random() < 0.55:
            return gen_md(r)
        return mutate_bytes(r, window(r, r.choice(s["md"]), r.choice([10, 60, 200])), r.choice([1, 2, 3, 6]))
    if workload == "word_diff":
        if r.random() < 0.7:
            out = []
            for _ in range(r.randint(1, 8)):
                a = junk(r, r.choice([4, 20, 60])).replace("\n", " ")
                b = a
                for _ in range(r.randint(0, 4)):
                    i = r.randrange(len(b) + 1)
                    b = b[:i] + junk(r, 3).replace("\n", " ") + b[i + r.randrange(6):]
                if r.random() < 0.04:
                    n = r.choice([199, 200, 201, 399, 400, 401, 999, 1000, 1001])
                    a, b = r.choice([("a " * n, "a b " * n), ("x" * n, "x" * (n - 1)), ("." * n, "," * n), ("é" * n, "é" * (n // 2))])
                out += [a, b]
            return mutate_bytes(r, "\n".join(out).encode(), r.choice([0, 0, 1]))
        return mutate_bytes(r, window(r, r.choice(s["pairs"]), 40), r.choice([1, 2, 4]))
    data = window(r, r.choice(s["text"] + s["md"] + s["patch"]), r.choice([10, 100]))
    return mutate_bytes(r, data, r.choice([1, 2, 4, 8]))


def without_short_escapes(data):
    """The one intended difference: the frozen baseline keeps the `\\b` and `\\f` escapes. Its
    input gets a control escape it does drop, in the same place, so nothing else is excused."""
    return re.sub(rb"\\[\s\S]", lambda m: rb"\u0001" if m[0] in (rb"\b", rb"\f") else m[0], data)


def clean_diff_lines(data):
    """The other intended difference: diff lines also drop C1 and any carriage return that is
    not the line's CRLF ending. Done to the baseline's input, line by line."""
    try:
        data.decode()  # input that is not UTF-8 must stay rejected, not be repaired here
    except UnicodeDecodeError:
        return data
    out = []
    for line in data.split(b"\n"):
        end = b"\r" if line.endswith(b"\r") else b""
        body = line[:len(line) - len(end)]
        out.append(re.sub(rb"\xc2[\x80-\x9f]", b"", body.replace(b"\r", b"")) + end)
    return b"\n".join(out)


def run(binary, workload, path):
    try:
        p = subprocess.run([binary, workload, path, "1", "--dump"], capture_output=True, timeout=10)
    except subprocess.TimeoutExpired:
        return "timeout", b"", b""
    if p.returncode == 0:
        return "ok", p.stdout, p.stderr
    if p.returncode in (1, 101, -6) and any(m in p.stderr for m in CLEAN):
        return "error", b"", p.stderr
    return "crash(%d)" % p.returncode, b"", p.stderr


def one(seed, index, s, only, tmp, out):
    r = random.Random("%d/%d" % (seed, index))
    workload = only or r.choices(WORKLOADS, WEIGHTS)[0]
    data = case(r, s, workload)
    path = os.path.join(tmp, "%d" % index)
    with open(path, "wb") as f:
        f.write(data)
    base_path = path
    change = None
    if workload in ("list_decode", "filter_sort", "detail_decode", "strip_json"):
        change = without_short_escapes
    elif workload in ("diff_parse", "highlight"):
        change = clean_diff_lines
    if change:
        base_path = path + ".base"
        with open(base_path, "wb") as f:
            f.write(change(data))
    res = {name: run(b, workload, base_path if name == "base" else path) for name, b in BINS.items()}
    os.unlink(path)
    if base_path != path:
        os.unlink(base_path)
    base = res["base"][:2]
    diff = [n for n in ("rust", "blood") if res[n][:2] != base]
    crashed = res["base"][0] not in ("ok", "error")
    if not diff and not crashed:
        return workload, res["base"][0], None
    name = "%s-%s" % (workload, hashlib.sha1(data).hexdigest()[:12])
    with open(os.path.join(out, name + ".in"), "wb") as f:
        f.write(data)
    info = {"seed": seed, "index": index, "workload": workload, "diff": diff, "bytes": len(data)}
    for n, (status, stdout, stderr) in res.items():
        info[n] = {"status": status, "stderr": stderr[-300:].decode(errors="replace")}
    for n in diff:
        a, b = res["base"][1].split(b"\n"), res[n][1].split(b"\n")
        i = next((i for i, (x, y) in enumerate(zip(a, b)) if x != y), min(len(a), len(b)))
        info[n]["first_diff"] = {"line": i, "base": a[i][:200].decode(errors="replace") if i < len(a) else None,
                                 n: b[i][:200].decode(errors="replace") if i < len(b) else None}
    with open(os.path.join(out, name + ".json"), "w") as f:
        json.dump(info, f, indent=1)
    return workload, res["base"][0], info


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--seed", type=int, default=1)
    ap.add_argument("--seconds", type=float, default=50)
    ap.add_argument("--only", choices=WORKLOADS)
    ap.add_argument("--jobs", type=int, default=3)
    ap.add_argument("--out", default="/tmp/bloodcore/fuzz")
    for name in BINS:
        ap.add_argument("--" + name, default=BINS[name])
    a = ap.parse_args()
    for name in BINS:
        BINS[name] = getattr(a, name)
    os.makedirs(a.out, exist_ok=True)
    s = load()
    start, index, total, by_status, found = time.monotonic(), 0, 0, {}, []
    with tempfile.TemporaryDirectory() as tmp, concurrent.futures.ThreadPoolExecutor(a.jobs) as pool:
        while time.monotonic() - start < a.seconds:
            batch = [pool.submit(one, a.seed, index + i, s, a.only, tmp, a.out) for i in range(a.jobs * 8)]
            index += len(batch)
            for f in batch:
                _, status, info = f.result()
                total += 1
                by_status[status] = by_status.get(status, 0) + 1
                if info:
                    found.append(info)
    print("seed=%d inputs=%d baseline=%s differing=%d (rust %d, blood %d)" % (
        a.seed, total, by_status, sum(1 for i in found if i["diff"]),
        sum("rust" in i["diff"] for i in found), sum("blood" in i["diff"] for i in found)))
    seen = {}
    for i in found:
        for n in i["diff"] or ["base"]:
            d = i[n].get("first_diff", {})
            key = (i["workload"], n, i["base"]["status"], i[n]["status"], str(d.get("base"))[:12])
            seen.setdefault(key, []).append(i)
    for key, group in sorted(seen.items()):
        small = min(group, key=lambda i: i["bytes"])
        print(len(group), key, "seed %d index %d %dB" % (small["seed"], small["index"], small["bytes"]))


if __name__ == "__main__":
    main()
