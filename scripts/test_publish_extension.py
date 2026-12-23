import contextlib
import io
import json
import os
import tempfile
import threading
import unittest
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from unittest import mock

import publish_extension

TOKEN = "secret-token-value"
ITEM = "publishers/pub/items/item"
FETCH = ("GET", f"/v2/{ITEM}:fetchStatus")
UPLOAD = ("POST", f"/upload/v2/{ITEM}:upload")
PUBLISH = ("POST", f"/v2/{ITEM}:publish")


def revision(version, state):
    return {"state": state, "distributionChannels": [{"deployPercentage": 100, "crxVersion": version}]}


LIVE = {"publishedItemRevisionStatus": revision("0.1.1", "PUBLISHED")}


class FakeStore(BaseHTTPRequestHandler):
    def reply(self):
        body = self.rfile.read(int(self.headers.get("Content-Length") or 0))
        key = (self.command, self.path)
        self.server.calls.append(key)
        self.server.bodies[key] = body
        self.server.auth.add(self.headers.get("Authorization"))
        queue = self.server.replies[key]
        # The last reply repeats, so an endless poll needs only one entry.
        code, payload = queue.pop(0) if len(queue) > 1 else queue[0]
        self.send_response(code)
        self.end_headers()
        self.wfile.write(json.dumps(payload).encode())

    do_GET = do_POST = reply

    def log_message(self, *args):
        pass


class PublishTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.server = ThreadingHTTPServer(("127.0.0.1", 0), FakeStore)
        threading.Thread(target=cls.server.serve_forever, args=(0.01,), daemon=True).start()

    @classmethod
    def tearDownClass(cls):
        cls.server.shutdown()
        cls.server.server_close()

    def publish(self, version, status=(LIVE,), upload=None, publish=None, timeout=5):
        self.server.calls, self.server.bodies, self.server.auth = [], {}, set()
        self.server.replies = {
            FETCH: [s if isinstance(s, tuple) else (200, s) for s in status],
            UPLOAD: [(200, upload or {"uploadState": "SUCCEEDED", "crxVersion": version})],
            PUBLISH: [publish or (200, {"state": "PENDING_REVIEW"})],
        }
        with tempfile.TemporaryDirectory() as directory:
            manifest = os.path.join(directory, "manifest.json")
            package = os.path.join(directory, "ext.zip")
            with open(manifest, "w") as file:
                json.dump({"version": version}, file)
            with open(package, "wb") as file:
                file.write(b"zip-bytes")
            env = {"CWS_PUBLISHER_ID": "pub", "CWS_ITEM_ID": "item", "CWS_ACCESS_TOKEN": TOKEN}
            output = io.StringIO()
            with mock.patch.dict(os.environ, env), contextlib.redirect_stdout(output), contextlib.redirect_stderr(output):
                code = publish_extension.main([
                    "--manifest", manifest, "--zip", package,
                    "--api", f"http://127.0.0.1:{self.server.server_port}",
                    "--timeout", str(timeout), "--interval", "0.01",
                ])
        self.assertNotIn(TOKEN, output.getvalue())
        return code, output.getvalue()

    def test_happy_path(self):
        code, output = self.publish("0.2.0")
        self.assertEqual(code, 0, output)
        self.assertEqual(self.server.calls, [FETCH, UPLOAD, PUBLISH, FETCH])
        self.assertEqual(self.server.bodies[UPLOAD], b"zip-bytes")
        self.assertEqual(self.server.auth, {f"Bearer {TOKEN}"})
        self.assertIn("Submitted 0.2.0: PENDING_REVIEW", output)

    def test_versions_compare_as_numbers(self):
        code, output = self.publish("0.1.10")
        self.assertEqual(code, 0, output)
        self.assertIn(PUBLISH, self.server.calls)

    def test_already_published_or_submitted(self):
        submitted = {**LIVE, "submittedItemRevisionStatus": revision("0.2.0", "PENDING_REVIEW")}
        for version, status in (("0.1.1", LIVE), ("0.1.1.0", LIVE), ("0.2.0", submitted)):
            with self.subTest(version=version):
                code, output = self.publish(version, status=(status,))
                self.assertEqual(code, 0, output)
                self.assertIn("already in the store", output)
                self.assertEqual(self.server.calls, [FETCH])

    def test_refuses_without_uploading(self):
        def submitted(version, state):
            return {**LIVE, "submittedItemRevisionStatus": revision(version, state)}

        cases = (
            ("0.1.0", LIVE, "is lower than 0.1.1"),
            ("0.1.1", submitted("0.2.0", "PENDING_REVIEW"), "is lower than 0.2.0"),
            ("0.3.0", submitted("0.2.0", "PENDING_REVIEW"), "0.2.0 is still PENDING_REVIEW"),
            ("0.3.0", submitted("0.2.0", "STAGED"), "0.2.0 is still STAGED"),
            ("0.2.0", submitted("0.2.0", "REJECTED"), "was REJECTED"),
        )
        for version, status, message in cases:
            with self.subTest(message=message):
                code, output = self.publish(version, status=(status,))
                self.assertEqual(code, 1, output)
                self.assertIn(message, output)
                self.assertEqual(self.server.calls, [FETCH])

    def test_new_version_after_rejection(self):
        status = {**LIVE, "submittedItemRevisionStatus": revision("0.2.0", "REJECTED")}
        code, output = self.publish("0.2.1", status=(status,))
        self.assertEqual(code, 0, output)
        self.assertIn(PUBLISH, self.server.calls)

    def test_async_upload_in_both_spellings(self):
        for spelling in ("IN_PROGRESS", "UPLOAD_IN_PROGRESS"):
            with self.subTest(spelling=spelling):
                polls = [LIVE, {"lastAsyncUploadState": spelling}, {"lastAsyncUploadState": "SUCCEEDED"}, LIVE]
                code, output = self.publish("0.2.0", status=polls, upload={"uploadState": spelling})
                self.assertEqual(code, 0, output)
                self.assertEqual(self.server.calls, [FETCH, UPLOAD, FETCH, FETCH, PUBLISH, FETCH])

    def test_failed_upload(self):
        code, output = self.publish("0.2.0", upload={"uploadState": "FAILED"})
        self.assertEqual(code, 1)
        self.assertIn("upload ended in state FAILED", output)
        self.assertNotIn(PUBLISH, self.server.calls)

    def test_async_upload_fails(self):
        code, output = self.publish(
            "0.2.0", status=(LIVE, {"lastAsyncUploadState": "FAILED"}), upload={"uploadState": "IN_PROGRESS"})
        self.assertEqual(code, 1)
        self.assertIn("upload ended in state FAILED", output)
        self.assertNotIn(PUBLISH, self.server.calls)

    def test_upload_time_limit(self):
        code, output = self.publish(
            "0.2.0", status=(LIVE, {"lastAsyncUploadState": "IN_PROGRESS"}),
            upload={"uploadState": "IN_PROGRESS"}, timeout=0.05)
        self.assertEqual(code, 1)
        self.assertIn("still IN_PROGRESS after", output)
        self.assertNotIn(PUBLISH, self.server.calls)

    def test_api_error_redacts_token(self):
        code, output = self.publish("0.2.0", status=((403, {"error": f"denied {TOKEN}"}),))
        self.assertEqual(code, 1)
        self.assertIn("HTTP 403", output)
        self.assertIn("denied ***", output)

    def test_publish_error(self):
        code, output = self.publish("0.2.0", publish=(400, {"error": "not ready"}))
        self.assertEqual(code, 1)
        self.assertIn("HTTP 400", output)


if __name__ == "__main__":
    unittest.main()
