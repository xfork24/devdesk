"""Disposable Host RPC test. Only synthetic material and loopback HTTP services."""

import argparse
import base64
import io
import json
import os
import re
import secrets
import subprocess
import sys
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from typing import ClassVar
from uuid import uuid4

from domain_client import Client
from PIL import Image, ImageDraw, ImageFont
from report_materials import ROOT, material
from report_package import upload


def synthetic_image():
    image = Image.new("RGB", (800, 180), "white")
    draw = ImageDraw.Draw(image)
    draw.text((35, 35), "ALPHA 284", font=ImageFont.load_default(size=65), fill="black")
    draw.text((470, 35), "PRIVATE", font=ImageFont.load_default(size=65), fill="black")
    data = io.BytesIO()
    image.save(data, "PNG")
    return material("synthetic.png", data.getvalue())


class Provider(BaseHTTPRequestHandler):
    events: ClassVar[list] = []

    def log_message(self, *args):
        pass

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        self.events.append((self.path, self.headers["Idempotency-Key"]))
        assert self.headers["Authorization"] == "Bearer synthetic-test-key"
        assert "synthetic.png" not in json.dumps(request)
        model = request["model"]
        if self.path == "/ocr":
            crop = request["image_base64"]
            reply = {
                "text": "ALPHA 284",
                "confidence": 0.4,
                "model": model,
                "revision": request["revision"],
                "words": [
                    {"text": "284", "box": [150, 30, 125, 65], "confidence": 0.4}
                ],
            }
        elif self.path == "/chat":
            assert '"confidence"' in request["messages"][0]["content"]
            crop = request["messages"][1]["content"][0]["image_url"]["url"].split(",")[
                1
            ]
            reply = {
                "model": model,
                "choices": [
                    {
                        "message": {
                            "content": json.dumps(
                                {"text": "ALPHA 285", "confidence": 0.95}
                            )
                        }
                    }
                ],
                "usage": {"prompt_tokens": 25, "completion_tokens": 7},
            }
        elif self.path == "/fail":
            self.send_error(503)
            return
        elif self.path == "/malformed":
            crop = request["image_base64"]
            reply = {
                "model": model,
                "text": "incomplete",
                "revision": request["revision"],
                "confidence": 1.5,
            }
        else:
            self.send_error(404)
            return
        image = Image.open(io.BytesIO(base64.b64decode(crop)))
        assert image.size == (824, 384), image.size
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.end_headers()
        self.wfile.write(json.dumps(reply).encode())


def exercise(client, config, provider):
    def create():
        return client.call(
            "project.create",
            command_id=uuid4().hex,
            payload={"title": "OCR " + uuid4().hex},
        )["id"]

    project = create()
    scope = {"project_id": project}

    def call(operation="ocr_options", materials=None, **kwargs):
        return client.call(
            "material.process",
            **scope,
            operation=operation,
            materials=materials or [],
            command_id=kwargs.pop("command_id", uuid4().hex),
            **kwargs,
        )

    pin = upload(client, scope, synthetic_image())
    regions = [{"key": "code", "rect": [0, 0, 0.5, 1]}]
    options = call()
    assert options["default_profile"] == "local"
    assert {p["id"] for p in options["profiles"]} == {
        "apple_vision",
        "tesseract",
        "local",
    }
    attrs = {
        "provider": "synthetic",
        "revision": "v2",
        "model": "fixed-2",
        "cost_micros": 5,
        "deployment": "local",
        "credential_env": "DEVDESK_OCR_KEY_TEST",
        "capabilities": ["image-input", "structured-output"],
    }
    ocr = {**attrs, "kind": "ocr_model", "endpoint": provider + "/ocr"}
    llm = {**attrs, "kind": "vision_llm", "endpoint": provider + "/chat"}

    def profile(name, endpoint="/ocr", budget=10):
        return {
            "id": name,
            "label": name,
            "budget_micros": budget,
            "max_attempts": 2,
            "min_confidence": 0.8,
            "engines": [{**ocr, "endpoint": provider + endpoint}, llm],
        }

    profiles = [
        profile("combined"),
        profile("fallback", "/fail"),
        profile("broken", "/malformed"),
        profile("budget", budget=5),
    ]
    external = profile("forbidden")
    external["engines"][0].update(
        deployment="external", endpoint="https://unavailable.invalid/ocr"
    )
    profiles.append(external)
    config.write_text(json.dumps({"projects": {project: {"profiles": profiles}}}))
    options = call()
    assert "synthetic-test-key" not in json.dumps(
        options
    ) and provider not in json.dumps(options)
    assert (
        next(p for p in options["profiles"] if p["id"] == "forbidden")["available"]
        is False
    )
    assert not Provider.events
    revision = options["policy_revision"]

    def read(profile_id, **options):
        return call(
            "recognize",
            [pin],
            regions=regions,
            ocr={"profile": profile_id, "policy_revision": revision},
            **options,
        )

    def reject(fn):
        try:
            fn()
        except RuntimeError:
            return
        raise AssertionError("Expected a denial")

    reject(lambda: read("forbidden"))
    reject(
        lambda: call(
            "recognize",
            [pin],
            ocr={
                "profile": "combined",
                "endpoint": provider + "/ocr",
                "policy_revision": revision,
            },
        )
    )
    cmd = uuid4().hex
    reply = read("combined", command_id=cmd)
    assert read("combined", command_id=cmd) == reply and len(Provider.events) == 2
    assert "synthetic-test-key" not in json.dumps(reply)
    assert reply["usage"]["reserved_micros"] == 10
    page = reply["materials"][0]
    assert (
        page["revision"] == pin["revision"]
        and page["material_id"] == pin["material_id"]
    )
    assert page["attempts"][0]["reason"] == "low_confidence"
    assert page["attempts"][1]["usage"]["prompt_tokens"] == 25
    region = page["regions"][0]
    assert region["disagreement"] and len(region["candidates"]) == 2
    assert region["candidates"][0]["words"][0]["box"] == [150, 30, 125, 65]
    assert region["confidence"] == 0.4 and region["confidence_source"] == "engine"
    assert region["candidates"][1]["confidence"] == 0.95
    assert region["candidates"][1]["confidence_source"] == "model_estimate"
    for name, reason in [("fallback", "http_503"), ("broken", "invalid_response")]:
        row = read(name)["materials"][0]
        assert (
            row["engine"] == "vision_llm" and row["attempts"][0]["reason"] == reason
        ), row
        assert row["regions"][0]["confidence_source"] == "model_estimate"
    limited = read("budget")["materials"][0]
    assert limited["attempts"][1]["reason"] == "budget_exceeded"
    assert len(Provider.events) == 7 and len({e[1] for e in Provider.events}) == 7
    config.write_text('{"projects":{}}')
    reject(lambda: read("combined", command_id=cmd))
    reject(lambda: read("combined"))
    assert len(Provider.events) == 7
    print("Loopback OCR and VLM, conflict, replay, budget and revocation verified")
    for p in call()["profiles"]:
        if p["id"] != "local" and p["available"]:
            revision = call()["policy_revision"]
            result = read(p["id"])["materials"][0]
            text = result["regions"][0]["text"]
            print("Local", p["id"], repr(text))
            assert text and result["engine"] == p["id"]
            assert 0 <= result["regions"][0]["confidence"] <= 1
    assert len(Provider.events) == 7
    transformed = call("image_transform", [pin], document={}, filename="out.png")
    assert transformed["verified"] and "output_base64" not in transformed
    assert call("image_info", [transformed["output"]])
    reject(lambda: call("image_transform", [pin], document={}, filename="out.pdf"))
    print("Image write, read and extension checks verified")
    capabilities = call("document_capabilities")

    def write(op, refs, name, **document):
        command = uuid4().hex

        def send(filename, options):
            return call(
                op, refs, filename=filename, document=options, command_id=command
            )

        result = send(name, document)
        assert result["verified"] and result["output"]["sha256"] == result["sha256"]
        assert "output_base64" not in result and result == send(name, document)
        reject(lambda: send("other-" + name, document))
        reject(lambda: send(name, {**document, "limit": 1}))
        return result["output"]

    book = write(
        "sheet_write",
        [],
        "template.xlsx",
        sheets=[{"name": "Stock", "rows": [["Qty"]]}],
    )
    filled = write(
        "sheet_write",
        [book],
        "filled.xlsx",
        sheets=[{"name": "Stock", "start": "A2", "rows": [[0]]}],
    )
    sheet = call("sheet_read", [filled], document={"range": "A1:A2"})
    assert [row[0]["data"]["value"] for row in sheet["rows"]] == ["Qty", 0]
    assert len(call("sheet_read", [book])["rows"]) == 1
    template = write("word_write", [], "template.docx", blocks=["Stock {{id}}"])
    letter = write("word_write", [template], "filled.docx", replace={"id": "B & C"})
    assert call("word_read", [letter])["blocks"][0]["text"] == "Stock B & C"
    assert call("word_read", [template])["blocks"][0]["text"] == "Stock {{id}}"
    print("Word and sheet templates, readback, replay and command conflicts verified")
    if all(capabilities["pdf"].values()):
        pdfs = []
        for number in (1, 2):
            buf = io.BytesIO()
            image = Image.new("RGB", (420, 200), "white")
            ImageDraw.Draw(image).text(
                (25, 50), f"Invoice {number}", fill="black", font_size=34
            )
            image.save(buf, "PDF")
            pdfs.append(
                upload(client, scope, material(f"{number}.pdf", buf.getvalue()))
            )
        merged = write("pdf_merge", pdfs, "joined.pdf")
        page = call("pdf_read", [merged], document={"limit": 1})
        assert page["page_count"] == page["next_page"] == 2
        rendered = write("pdf_render", [merged], "second.png", page=2, resolution=420)
        assert call("image_info", [rendered])["size"] == [420, 200]
        reject(lambda: call("pdf_read", [merged], document={"page": 3}))
        print("PDF merge, paged read, render and image reuse verified")
    else:
        print("Missing Poppler tools, PDF checks skipped", capabilities["pdf"])


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--host", type=Path, required=True)
    args = parser.parse_args()
    with (
        tempfile.TemporaryDirectory(prefix="ocr-host-") as tmp,
        ThreadingHTTPServer(("127.0.0.1", 0), Provider) as server,
    ):
        threading.Thread(target=server.serve_forever, daemon=True).start()
        output = Path(tmp)
        config = output / "ocr.json"
        config.touch(mode=0o600)
        config.write_text('{"projects":{}}')
        env = {
            k: v
            for k, v in os.environ.items()
            if k in ("PATH", "TMPDIR", "LANG", "USER", "TESSDATA_PREFIX")
        }
        env.update(
            HOME=tmp,
            DEVDESK_PYTHON=sys.executable,
            DEVDESK_SDK=str(ROOT / "sdk/domain"),
            DEVDESK_OCR_CONFIG=str(config),
            DEVDESK_ACCESS_TOKEN=secrets.token_hex(32),
            DEVDESK_OCR_KEY_TEST="synthetic-test-key",
        )
        os.environ.pop("DEVDESK_TEST_SESSION_COOKIE", None)
        os.environ["DEVDESK_VERIFY_ACCESS_TOKEN"] = env["DEVDESK_ACCESS_TOKEN"]
        log = output / "host.log"
        with log.open("w") as stream:
            host = subprocess.Popen(
                [
                    str(args.host.resolve()),
                    "--data",
                    str(output / "data"),
                    "--host",
                    "127.0.0.1",
                    "--port",
                    "0",
                ],
                env=env,
                cwd=tmp,
                stdout=stream,
                stderr=stream,
            )
            try:
                deadline = time.monotonic() + 25
                while host.poll() is None and time.monotonic() < deadline:
                    origin = re.search(r"http://127\.0\.0\.1:[1-9]\d*", log.read_text())
                    if origin:
                        exercise(
                            Client(origin[0], timeout=90),
                            config,
                            f"http://127.0.0.1:{server.server_port}",
                        )
                        assert "synthetic-test-key" not in log.read_text()
                        return
                    time.sleep(0.1)
                raise RuntimeError(log.read_text()[-800:])
            finally:
                server.shutdown()
                host.terminate()
                try:
                    host.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    host.kill()
                    host.wait()


if __name__ == "__main__":
    main()
