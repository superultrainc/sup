#!/usr/bin/env python3
"""Upload the extension zip to the Chrome Web Store and submit it, unless that version is already there."""

import argparse
import json
import os
import sys
import time
import urllib.error
import urllib.request

API = "https://chromewebstore.googleapis.com"
# Google's docs disagree on the spelling.
IN_PROGRESS = {"IN_PROGRESS", "UPLOAD_IN_PROGRESS"}


class PublishError(Exception):
    pass


class NoRedirect(urllib.request.HTTPRedirectHandler):
    # urllib would forward the Authorization header to wherever the redirect points.
    def redirect_request(self, *args):
        return None


class Store:
    def __init__(self, base, publisher, item, token):
        self.base = base
        self.name = f"publishers/{publisher}/items/{item}"
        self.token = token
        self.opener = urllib.request.build_opener(NoRedirect)

    def request(self, method, path, body=None, content_type=None):
        headers = {"Authorization": f"Bearer {self.token}"}
        if content_type:
            headers["Content-Type"] = content_type
        request = urllib.request.Request(self.base + path, data=body, headers=headers, method=method)
        try:
            with self.opener.open(request, timeout=120) as response:
                return json.load(response)
        except urllib.error.HTTPError as error:
            detail = error.read().decode(errors="replace").replace(self.token, "***")[:2000]
            raise PublishError(f"{method} {path} returned HTTP {error.code}: {detail}") from None
        except (OSError, ValueError) as error:
            raise PublishError(f"{method} {path} failed: {error}") from None

    def status(self):
        return self.request("GET", f"/v2/{self.name}:fetchStatus")

    def upload(self, package):
        return self.request("POST", f"/upload/v2/{self.name}:upload", package, "application/zip")

    def publish(self):
        body = json.dumps({"publishType": "DEFAULT_PUBLISH"}).encode()
        return self.request("POST", f"/v2/{self.name}:publish", body, "application/json")


def parse_version(text):
    parts = str(text).split(".")
    if not 1 <= len(parts) <= 4 or not all(p.isascii() and p.isdigit() for p in parts):
        raise PublishError(f"not an extension version: {text!r}")
    # Padded so that 1.0 and 1.0.0 compare equal.
    return tuple(int(p) for p in parts) + (0,) * (4 - len(parts))


def versions(revision):
    return [c["crxVersion"] for c in revision.get("distributionChannels", []) if c.get("crxVersion")]


def describe(status):
    lines = []
    for label, key in (("published", "publishedItemRevisionStatus"), ("submitted", "submittedItemRevisionStatus")):
        revision = status.get(key)
        if revision:
            lines.append(f"{label}: {', '.join(versions(revision)) or '?'} {revision.get('state', '?')}")
        else:
            lines.append(f"{label}: none")
    lines += [f"WARNING: the store reports this item as {flag}" for flag in ("takenDown", "warned") if status.get(flag)]
    return "\n".join(lines)


def needs_upload(version, status):
    """False if the store already has this version; raises if it must not be uploaded."""
    wanted = parse_version(version)
    published = status.get("publishedItemRevisionStatus") or {}
    submitted = status.get("submittedItemRevisionStatus") or {}
    known = versions(published) + versions(submitted)

    newest = max(known, key=parse_version, default=None)
    if newest and wanted < parse_version(newest):
        raise PublishError(f"manifest version {version} is lower than {newest} in the store; bump it")
    if wanted in map(parse_version, versions(submitted)):
        state = submitted.get("state")
        if state in ("REJECTED", "CANCELLED"):
            raise PublishError(f"version {version} was {state}; bump it, or resubmit it in the dashboard")
        return False
    if wanted in map(parse_version, versions(published)):
        return False
    if submitted.get("state") in ("PENDING_REVIEW", "STAGED"):
        earlier = ", ".join(versions(submitted)) or "an earlier version"
        raise PublishError(
            f"{earlier} is still {submitted['state']}; wait for it (or cancel or publish it in the dashboard), "
            f"then re-run to submit {version}"
        )
    return True


def upload_and_wait(store, package, version, timeout, interval):
    result = store.upload(package)
    state = result.get("uploadState")
    deadline = time.monotonic() + timeout
    while state in IN_PROGRESS:
        if time.monotonic() >= deadline:
            raise PublishError(f"upload still {state} after {timeout:g}s")
        print(f"upload {state}, waiting", flush=True)
        time.sleep(interval)
        state = store.status().get("lastAsyncUploadState")
    if state != "SUCCEEDED":
        raise PublishError(
            f"upload ended in state {state}: {json.dumps(result)}\n"
            f"If an earlier run already uploaded {version}, submit it in the dashboard or bump the version."
        )
    uploaded = result.get("crxVersion")
    if uploaded and parse_version(uploaded) != parse_version(version):
        raise PublishError(f"the store read version {uploaded} from the zip, the manifest says {version}")


def run(store, version, package, timeout, interval):
    status = store.status()
    print(describe(status))
    if not needs_upload(version, status):
        print(f"Version {version} is already in the store; nothing to do.")
        return
    print(f"Uploading {version}", flush=True)
    upload_and_wait(store, package, version, timeout, interval)
    result = store.publish()
    state = result.get("state")
    for warning in (result.get("warningInfo") or {}).get("warnings", []):
        print(f"WARNING: {warning.get('reason')}: {warning.get('description')}")
    if state in ("REJECTED", "CANCELLED"):
        raise PublishError(f"publish returned state {state}")
    print(f"Submitted {version}: {state}")
    print(describe(store.status()))


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--manifest", default="extension/manifest.json")
    parser.add_argument("--zip", default="sup-extension.zip")
    parser.add_argument("--api", default=API)
    parser.add_argument("--timeout", type=float, default=600, help="seconds to wait for upload processing")
    parser.add_argument("--interval", type=float, default=5)
    args = parser.parse_args(argv)

    try:
        env = {}
        for name in ("CWS_PUBLISHER_ID", "CWS_ITEM_ID", "CWS_ACCESS_TOKEN"):
            env[name] = os.environ.get(name, "").strip()
            if not env[name]:
                raise PublishError(f"{name} is not set")
        with open(args.manifest, encoding="utf-8") as file:
            version = json.load(file)["version"]
        with open(args.zip, "rb") as file:
            package = file.read()
        store = Store(args.api, env["CWS_PUBLISHER_ID"], env["CWS_ITEM_ID"], env["CWS_ACCESS_TOKEN"])
        run(store, version, package, args.timeout, args.interval)
    except (PublishError, OSError, KeyError, ValueError) as error:
        print(f"error: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
