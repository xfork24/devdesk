"""Loopback-only OCR simulator, with per-image anomalies and detached receipts."""

import base64
import io
import json
import secrets
import subprocess
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

from PIL import Image, ImageDraw

FIELDS = [
    ("AB-101", 0.72),  # plausible, under the project's threshold
    ("AB-102", 0.40),  # ask a second provider, which disagrees
    ("AB-103", None),  # valid reading with no score
    ("2300 mm", 0.99),  # wrong unit
    ("33.5 m", 0.96),
    ("0 mm", 0.90),  # exactly at the threshold
    ("", None),
]
CENTRES = [
    (1096, 921),
    (1096, 1038),
    (1096, 1157),
    (502, 1273),
    (502, 1332),
    (502, 1389),
    (502, 1445),
]
ANCHORS = "RC PILE DRIVING RECORD Details of RC Pile 1st Pile Installation Load"
PROVIDER = {"provider": "synthetic", "model": "fixed-2", "revision": "v2"}


def page(unavailable=False):
    """The printed colour key identifies each crop, independently of call order."""
    img = Image.new("RGB", (1350, 1900), "white")
    pen = ImageDraw.Draw(img)
    if unavailable:
        pen.rectangle((625, 900, 725, 1000), fill="black")
    else:
        pen.text((90, 120), ANCHORS, font_size=23, fill="black")
        for i, (x, y) in enumerate(CENTRES):
            pen.rectangle(
                (x - 13, y - 12, x + 13, y + 12), fill=(20 * (i + 1), 130, 150)
            )
            pen.text((x + 15, y - 10), FIELDS[i][0], font_size=19, fill="black")
    buf = io.BytesIO()
    img.save(buf, "PNG")
    return buf.getvalue()


def reading(data, alternative=False):
    with Image.open(io.BytesIO(data)) as image:
        r, g, b = image.convert("RGB").getpixel((image.width // 2, image.height // 2))
        if image.width > 1000:
            return ("UNKNOWN" if r == 0 else ANCHORS), 1
        assert (g, b) == (130, 150) and r in range(20, 141, 20), (r, g, b)
        if alternative and r == 40:
            return "AB-202", 0.9
        return FIELDS[r // 20 - 1]


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        if self.headers.get("Authorization") != "Bearer " + self.server.token:
            return self.send_error(403)
        message = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        key = self.headers["Idempotency-Key"]
        assert len(key) == 64
        assert (
            message["model"] == PROVIDER["model"]
            and message["revision"] == PROVIDER["revision"]
        )
        image = base64.b64decode(message["image_base64"], validate=True)
        value, score = reading(image, self.path == "/second")
        self.server.calls.append((self.path, key))
        if self.path == "/delayed":
            self.server.received.set()
            self.server.release.wait(timeout=60)
        result = {**PROVIDER, "text": value, "confidence": score, "usage": {"pages": 1}}
        try:
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.end_headers()
            self.wfile.write(json.dumps(result).encode())
        except (BrokenPipeError, ConnectionResetError):
            pass  # expected on cancellation


class Provider(ThreadingHTTPServer):
    def __init__(self, root):
        super().__init__(("127.0.0.1", 0), Handler)
        self.token = secrets.token_hex(24)
        self.received = threading.Event()
        self.release = threading.Event()
        self.calls = []
        self.receipts = root / "receipts"
        self.receipts.mkdir(mode=0o700)
        self.key = root / "provider.pem"
        subprocess.run(
            ["openssl", "genpkey", "-algorithm", "ED25519", "-out", self.key],
            check=True,
        )
        der = subprocess.check_output(
            ["openssl", "pkey", "-in", self.key, "-pubout", "-outform", "DER"]
        )
        self.public = base64.b64encode(der[-32:]).decode()

    def config(self, project, config: Path, *, calibration=None):
        def engine(path):
            return {
                **PROVIDER,
                "kind": "ocr_model",
                "cost_micros": 5,
                "deployment": "local",
                "credential_env": "DEVDESK_OCR_KEY_SERVICE",
                "capabilities": ["image-input"],
                "receipt_public_key": self.public,
                "endpoint": f"http://127.0.0.1:{self.server_port}/{path}",
            }

        def profile(name, engines):
            return {
                "id": name,
                "label": name,
                "budget_micros": 200,
                "min_confidence": 0.5,
                "max_attempts": len(engines),
                "engines": [engine(path) for path in engines],
            }

        policy = {
            "receipt_directory": str(self.receipts),
            "profiles": [
                profile("mixed", ["first", "second"]),
                profile("delayed", ["delayed"]),
            ],
        }
        if calibration:
            policy["calibration"] = calibration
        config.write_text(json.dumps({"projects": {project: policy}}))

    def attest(self, key, *, actual=None, corrupt=False):
        """Sign only the provider's own event; never open the Host's data store."""
        actual = actual or key
        assert self.calls.count(("/delayed", actual)) == 1
        payload = json.dumps(
            {
                **PROVIDER,
                "request_id": actual,
                "status": "charged",
                "charged_micros": 5,
            },
            separators=(",", ":"),
        )
        tmp = self.key.with_suffix(".payload")
        tmp.write_text("devdesk-ocr-receipt-v1\n" + payload)
        signature = subprocess.check_output(
            [
                "openssl",
                "pkeyutl",
                "-sign",
                "-rawin",
                "-inkey",
                self.key,
                "-in",
                tmp,
            ]
        )
        if corrupt:
            signature = bytes([signature[0] ^ 1]) + signature[1:]
        proof = {"payload": payload, "signature": base64.b64encode(signature).decode()}
        tmp.write_text(json.dumps(proof))
        tmp.replace(self.receipts / (key + ".json"))
