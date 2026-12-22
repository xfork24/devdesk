"""Recognition through the SDK runner: engine failures and batches. Loopback engines only."""

import base64
import io
import json
import os
import subprocess
import sys
import tempfile
import threading
import unittest
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

from PIL import Image

LIB = Path(__file__).resolve().parents[2] / "sdk/domain/lib/materials"
sys.path.insert(0, str(LIB))
from inputs import digest


class Engine(BaseHTTPRequestHandler):
    """A dedicated OCR service: `reply` decides what each request gets."""

    reply = staticmethod(lambda request: {"text": "A1", "confidence": 0.9})
    seen: list = []

    def log_message(self, *args):
        pass

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        type(self).seen.append(self.headers["Idempotency-Key"])
        answer = type(self).reply(request)
        if isinstance(answer, int):
            self.send_error(answer)
            return
        body = json.dumps({"model": request["model"], "revision": request["revision"], **answer}).encode()
        self.send_response(200)
        self.end_headers()
        self.wfile.write(body)


def image(shade=255):
    out = io.BytesIO()
    Image.new("RGB", (40, 40), (shade, shade, shade)).save(out, "PNG")
    data = out.getvalue()
    return {"name": f"{shade}.png", "sha256": digest(data), "content_base64": base64.b64encode(data).decode()}


def region(key):
    return {"key": key, "rect": [0, 0, 1, 1]}


class Recognition(unittest.TestCase):
    def setUp(self):
        self.server = ThreadingHTTPServer(("127.0.0.1", 0), Engine)
        threading.Thread(target=self.server.serve_forever, daemon=True).start()
        self.addCleanup(self.server.server_close)
        self.addCleanup(self.server.shutdown)
        Engine.seen = []
        Engine.reply = staticmethod(lambda request: {"text": "A1", "confidence": 0.9})

    def engine(self, port=None, model="reader"):
        return {"kind": "ocr_model", "provider": "scanner", "model": model, "revision": "1",
                "deployment": "local", "cost_micros": 1,
                "endpoint": f"http://127.0.0.1:{port or self.server.server_port}/ocr"}

    def run_sdk(self, request, engines, context=None):
        profile = {"id": "scan", "label": "scan", "engines": engines, "budget_micros": 1000}
        env = {"PATH": os.defpath, "DEVDESK_OCR_CONTEXT": json.dumps(
            {"selected": "scan", "profiles": [profile], "batch_id": "b", **(context or {})})}
        done = subprocess.run([sys.executable, "-B", str(LIB / "run.py")], env=env, check=True,
                              input=json.dumps({"operation": "recognize", **request}).encode(), capture_output=True)
        return json.loads(done.stdout)

    def refused_port(self):
        server = ThreadingHTTPServer(("127.0.0.1", 0), Engine)
        port = server.server_port
        server.server_close()
        return port

    def test_a_refused_connection_fails_the_call_instead_of_reading_blanks(self):
        reply = self.run_sdk({"materials": [image()], "regions": [region("a")]}, [self.engine(self.refused_port())])
        self.assertFalse(reply["ok"], reply)
        error = reply["error"]
        self.assertEqual(error["code"], "dependency_unavailable")
        for part in ("scanner reader", "连接被拒绝", "重试"):
            self.assertIn(part, error["message"])
        self.assertIs(error["sent"], False)

    def test_an_engine_that_stops_midway_fails_the_whole_call(self):
        Engine.reply = staticmethod(lambda request: {"text": "A1"} if len(Engine.seen) == 1 else 503)
        reply = self.run_sdk({"materials": [image()], "regions": [region("a"), region("b")]}, [self.engine()])
        self.assertEqual(reply["error"]["code"], "dependency_unavailable")
        self.assertIn("503", reply["error"]["message"])
        self.assertIs(reply["error"]["sent"], True)

    def test_a_page_read_as_blank_stays_a_normal_empty_result(self):
        Engine.reply = staticmethod(lambda request: {"text": "", "confidence": None})
        reply = self.run_sdk({"materials": [image()], "regions": [region("a")]}, [self.engine()])
        page = reply["result"]["materials"][0]
        self.assertEqual((page["regions"][0]["text"], page["engine"]), ("", None))

    def test_the_next_engine_still_reads_when_the_first_is_down(self):
        reply = self.run_sdk({"materials": [image()], "regions": [region("a")]},
                             [self.engine(self.refused_port(), "first"), self.engine()])
        page = reply["result"]["materials"][0]
        self.assertEqual(page["regions"][0]["text"], "A1")
        self.assertEqual(page["attempts"][0]["reason"], "connection_refused")

    def test_a_dead_engine_is_not_called_again_for_every_region(self):
        reply = self.run_sdk({"materials": [image()], "regions": [region(str(i)) for i in range(5)]},
                             [self.engine(self.refused_port(), "first"), self.engine()])
        reasons = [a["reason"] for a in reply["result"]["materials"][0]["attempts"] if a["model"] == "first"]
        self.assertEqual(reasons, ["connection_refused"] * 5)

    def test_unusable_answers_for_a_whole_page_fail_but_a_partly_read_page_is_kept(self):
        Engine.reply = staticmethod(lambda request: {"text": 5})
        request = {"materials": [image()], "regions": [region("a"), region("b")]}
        self.assertEqual(self.run_sdk(request, [self.engine()])["error"]["code"], "dependency_unavailable")
        Engine.seen = []
        Engine.reply = staticmethod(lambda r: {"text": "A1"} if len(Engine.seen) == 1 else {"text": 5})
        page = self.run_sdk(request, [self.engine()])["result"]["materials"][0]
        self.assertEqual([r["text"] for r in page["regions"]], ["A1", ""])

    def test_form_alignment_needs_engines_of_this_machine(self):
        request = {"materials": [image()], "regions": [region("a")],
                   "document": {"form_frame": [0.1, 0.1, 0.8, 0.8]}}
        refused = self.run_sdk(request, [self.engine()])
        self.assertIn("本机识别引擎", refused["error"]["message"])

    def test_a_batch_continues_request_numbers_and_budget(self):
        regions = [region(str(i)) for i in range(4)]
        whole = self.run_sdk({"materials": [image(1), image(2)], "regions": regions}, [self.engine()])["result"]
        numbers = [a["request_id"] for a in whole["materials"][1]["attempts"]][2:]
        part = self.run_sdk({"materials": [image(2)], "regions": regions,
                             "batch": {"first_material": 1, "first_region": 2, "regions": 2, "reserved_micros": 6}},
                            [self.engine()])["result"]
        page = part["materials"][0]
        self.assertEqual([r["key"] for r in page["regions"]], ["2", "3"])
        self.assertEqual([a["request_id"] for a in page["attempts"]], numbers)
        self.assertEqual(part["usage"]["reserved_micros"], 8)


if __name__ == "__main__":
    unittest.main()
