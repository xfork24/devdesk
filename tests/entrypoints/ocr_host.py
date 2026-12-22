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
from material_v4 import evaluate, reconciliation, scores
from PIL import Image, ImageDraw, ImageFont
from report_materials import ROOT, material
from report_package import upload


def native_pdf():
    # Small synthetic text layer in a built-in monospaced PDF font.
    text = b"BT /F1 20 Tf 25 145 Td (Code        Quantity) Tj 0 -38 Td (BETA        16) Tj ET"
    objects = [
        b"<< /Type /Catalog /Pages 2 0 R >>",
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 420 200] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>",
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Courier >>",
        b"<< /Length %d >>\nstream\n" % len(text) + text + b"\nendstream",
    ]
    data = b"%PDF-1.4\n"
    rows = b"0000000000 65535 f \n"
    for i, obj in enumerate(objects, 1):
        rows += b"%010d 00000 n \n" % len(data)
        data += b"%d 0 obj\n" % i + obj + b"\nendobj\n"
    return material(
        "native.pdf",
        data
        + b"xref\n0 6\n"
        + rows
        + b"trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n%d\n%%%%EOF" % len(data),
    )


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


def benchmark(client, scope, call, count):
    """Cold, serial, browser-sized waves. Timing starts with bytes ready for upload."""
    from statistics import quantiles

    prepared = []
    for i in range(count):
        image = Image.new("RGB", (800, 180), "white")
        draw = ImageDraw.Draw(image)
        draw.text((30, 35), "GOODS", font_size=60, fill="black")
        draw.text((475, 35), str(1200 + i), font_size=64, fill="black")
        data = io.BytesIO()
        image.save(data, "PNG")
        prepared.append(material(f"receipt-{i}.png", data.getvalue()))
    options = call()
    profile = next(
        p["id"]
        for p in options["profiles"]
        if p["available"] and p["id"] in ("apple_vision", "tesseract")
    )
    selector = {"profile": profile, "policy_revision": options["policy_revision"]}
    regions = [{"key": "quantity", "rect": [0.5, 0, 0.5, 1]}]
    template = {
        "id": "receipt",
        "anchors": ["GOODS"],
        "mode": "page",
        "regions": regions,
    }
    latency = []
    attempts = cost = failures = accepted = wrong = missing = 0
    first = None
    start = time.monotonic()
    for base in range(0, count, 8):
        wave = time.monotonic()
        refs = [upload(client, scope, x) for x in prepared[base : base + 8]]
        a, b = uuid4().hex, uuid4().hex
        full = call("recognize", refs, command_id=a, ocr=selector)
        layouts = []
        for ref in refs:
            layout_id = uuid4().hex
            layout = call(
                "layout",
                [ref],
                command_id=layout_id,
                document={"ocr_command": a, "templates": [template]},
            )
            layouts.append(
                layout_id
                if layout["matched"]
                and layout["regions"][0]["rect"] == regions[0]["rect"]
                else None
            )
        detail = call("recognize", refs, command_id=b, ocr=selector, regions=regions)
        for result in (full, detail):
            cost += result["usage"]["reserved_micros"]
            attempts += sum(len(p["attempts"]) for p in result["materials"])
        for i, (ref, layout_id) in enumerate(zip(refs, layouts, strict=True)):
            if not layout_id:
                failures += 1
                continue
            row = call(
                "extract",
                [ref],
                document={
                    "ocr_command": b,
                    "layout_command": layout_id,
                    "fields": [{"key": "quantity", "type": "integer"}],
                },
            )
            field = row["fields"]["quantity"]
            first = first or time.monotonic() - start
            latency.append(time.monotonic() - wave)
            missing += int(field.get("confidence") is None)
            if not row["needs_review"] and field["confidence"] >= 0.9:
                accepted += 1
                wrong += int(field["value"] != 1200 + base + i)
        print("wave", base + len(refs), "of", count, flush=True)
    print(
        json.dumps(
            {
                "engine": profile,
                "count": count,
                "first_s": first,
                "total_s": time.monotonic() - start,
                "wave_to_field_p95_s": quantiles(latency, n=100, method="inclusive")[
                    94
                ],
                "attempts": attempts,
                "failed_layout": failures,
                "missing": missing,
                "auto": accepted,
                "wrong": wrong,
                "review": count - accepted,
                "cost_micros": cost,
            }
        )
    )
    assert cost == 0 and len(latency) + failures == count


def exercise(client, config, provider, batch=0):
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

    if batch:
        return benchmark(client, scope, call, batch)
    pin = upload(client, scope, synthetic_image())
    regions = [{"key": "code", "rect": [0, 0, 0.5, 1]}]
    options = call()
    assert options["default_profile"] == "local"
    offered = {p["id"] for p in options["profiles"]}
    assert {"apple_vision", "tesseract", "local"} <= offered, offered
    # Whatever else is offered is an engine this Host registered as an extension.
    assert all(name.startswith("ocr.") for name in offered - {"apple_vision", "tesseract", "local"}), offered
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
    table = evaluate({"samples": scores(), "min_samples": 2})["table"]
    config.write_text(
        json.dumps(
            {"projects": {project: {"profiles": profiles, "calibration": table}}}
        )
    )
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
    assert (
        options["material_version"] == 4
        and options["calibration_version"] == table["version"]
    )
    calibration = {
        "version": table["version"],
        "language": "en",
        "script": "printed",
        "fields": {"code": "code"},
    }
    reject(lambda: read("budget", calibration={**calibration, "version": "wrong"}))
    calibrated = read("budget", calibration=calibration)["materials"][0]["regions"][0]
    assert (
        calibrated["confidence"] == 0.4 and calibrated["calibrated_confidence"] == 0.5
    ), calibrated
    config.write_text('{"projects":{}}')
    reject(lambda: read("combined", command_id=cmd))
    reject(lambda: read("combined"))
    assert len(Provider.events) == 8
    print("Loopback OCR and VLM, conflict, replay, budget and revocation verified")
    for p in call()["profiles"]:
        if p["id"] != "local" and p["available"]:
            revision = call()["policy_revision"]
            result = read(p["id"])["materials"][0]
            text = result["regions"][0]["text"]
            print("Local", p["id"], repr(text))
            # Engines registered as extensions all run through the local model adapter.
            assert text and result["engine"] in (p["id"], "local_model"), result["engine"]
            assert 0 <= result["regions"][0]["confidence"] <= 1
    assert len(Provider.events) == 8
    command = uuid4().hex
    whole = call("recognize", [pin], command_id=command)
    doc = {
        "ocr_command": command,
        "templates": [
            {"id": "test", "anchors": ["ALPHA"], "mode": "page", "regions": regions}
        ],
    }
    layout_id = uuid4().hex
    layout = call("layout", [pin], document=doc, command_id=layout_id)
    assert layout == call("layout", [pin], document=doc, command_id=layout_id)
    if whole["materials"][0].get("engine"):
        assert layout["matched"], layout
        field_id = uuid4().hex
        call("recognize", [pin], regions=regions, command_id=field_id)
        args = {
            "fields": [{"key": "code"}],
            "layout_command": layout_id,
            "ocr_command": field_id,
        }
        result = call("extract", [pin], document=args)
        assert result["fields"]["code"]["source"]["rect"] == regions[0]["rect"]
        assert "284" in result["fields"]["code"]["raw"]
        reject(
            lambda: call("extract", [pin], document={**args, "ocr_command": command})
        )
        reject(
            lambda: call(
                "extract", [pin], document={**args, "layout_command": field_id}
            )
        )
        reject(
            lambda: call(
                "layout", [pin], document={**doc, "rotation": 90}, command_id=layout_id
            )
        )
    # Obtain an authorized full-page receipt and a layout, then revoke
    # that version while retaining the local field receipt.
    if whole["materials"][0].get("engine"):
        active = call()
        scoped = uuid4().hex
        grant_layout = uuid4().hex
        call(
            "recognize",
            [pin],
            command_id=scoped,
            ocr={"profile": "local", "policy_revision": active["policy_revision"]},
        )
        call(
            "layout",
            [pin],
            document={**doc, "ocr_command": scoped},
            command_id=grant_layout,
        )
        config.write_text(json.dumps({"projects": {project: {"profiles": []}}}))
        reject(
            lambda: call(
                "extract", [pin], document={**args, "layout_command": grant_layout}
            )
        )
        config.write_text('{"projects":{}}')
    other = {"project_id": create()}
    duplicate = upload(client, other, synthetic_image())
    reject(
        lambda: client.call(
            "material.process",
            **other,
            operation="layout",
            command_id=uuid4().hex,
            materials=[duplicate],
            document=doc,
        )
    )
    print("Sealed form, candidate source, replay and cross-project checks verified")
    req = reconciliation()
    refs = [upload(client, scope, x) for x in req["materials"]]
    projected = call("preview", refs[::-1], plan=req["plan"], day=req["day"])
    reject(
        lambda: call(
            "render",
            refs,
            expected_projection=projected["projection_digest"],
            plan={**req["plan"], "missing": "zero"},
            day=req["day"],
        )
    )
    rid = uuid4().hex
    rendered = call(
        "render",
        refs,
        command_id=rid,
        expected_projection=projected["projection_digest"],
        plan=req["plan"],
        day=req["day"],
    )
    assert projected["projection_digest"] == rendered["projection_digest"]
    assert rendered["samples"][0]["values"][5:7] == ["20", "3"]
    assert rendered == call(
        "render",
        refs,
        command_id=rid,
        expected_projection=projected["projection_digest"],
        plan=req["plan"],
        day=req["day"],
    )
    reject(
        lambda: call(
            "render",
            refs,
            command_id=rid,
            plan={**req["plan"], "missing": "zero"},
            day=req["day"],
        )
    )
    print(
        "Three-source calculation, projection digest, immutable output and replay verified"
    )
    transformed = call("image_transform", [pin], document={}, filename="out.png")
    assert transformed["verified"] and "output_base64" not in transformed
    assert call("image_info", [transformed["output"]])
    reject(lambda: call("layout", [transformed["output"]], document=doc))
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
        render_id, scan_id = uuid4().hex, uuid4().hex
        raster = call(
            "pdf_render",
            [merged],
            document={"page": 2},
            filename="scan.png",
            command_id=render_id,
        )
        call("recognize", [raster["output"]], command_id=scan_id)
        link = {"page": 2, "render_command": render_id, "ocr_command": scan_id}
        scan_spec = {"fields": [{"key": "Invoice"}], "scans": [link]}
        report = call("extract", [merged], document=scan_spec)
        assert (
            report["pages"]
            == [{"page": 1, "mode": "needs_ocr"}, {"page": 2, "mode": "ocr"}]
            and report["partial"]
        )
        reject(
            lambda: call(
                "extract",
                [merged],
                document={**scan_spec, "scans": [{**link, "page": 1}]},
            )
        )
        reject(
            lambda: call(
                "extract",
                [merged],
                document={**scan_spec, "scans": [{**link, "ocr_command": command}]},
            )
        )
        print("PDF merge, paged read, render and image reuse verified")
        if any(p["id"] == "tesseract" and p["available"] for p in call()["profiles"]):
            native = upload(client, scope, native_pdf())
            photo = Image.new("RGB", (800, 250), "white")
            draw = ImageDraw.Draw(photo)
            draw.text((24, 85), "ALPHA", font_size=58, fill="black")
            draw.text((420, 85), "284", font_size=58, fill="black")
            buf = io.BytesIO()
            photo.save(buf, "PDF")
            scan = upload(client, scope, material("slip.pdf", buf.getvalue()))
            mixed = write("pdf_merge", [native, scan], "mixed.pdf")
            render_id, scan_id = uuid4().hex, uuid4().hex
            png = call(
                "pdf_render",
                [mixed],
                filename="slip.png",
                document={"page": 2, "resolution": 800},
                command_id=render_id,
            )["output"]
            call(
                "recognize",
                [png],
                ocr={
                    "profile": "tesseract",
                    "policy_revision": call()["policy_revision"],
                },
                command_id=scan_id,
            )
            columns = [{"key": "Code"}, {"key": "Quantity", "type": "integer"}]
            combined = call(
                "extract",
                [mixed],
                document={
                    "table": {"columns": columns},
                    "scans": [
                        {"page": 2, "render_command": render_id, "ocr_command": scan_id}
                    ],
                },
            )
            assert not combined["partial"] and not combined["needs_review"], combined
            assert [r["cells"]["Code"]["source"]["page"] for r in combined["rows"]] == [
                1,
                2,
            ]
            rows = [
                [r["cells"][c["key"]]["value"] for c in columns]
                for r in combined["rows"]
            ]
            assert rows == [["BETA", 16], ["ALPHA", 284]], combined
            body = [["Code", "Quantity"], *rows]
            ledger = write(
                "sheet_write",
                [],
                "ledger.xlsx",
                sheets=[{"name": "Stock", "start": "A1", "rows": body}],
            )
            note = write(
                "word_write",
                [],
                "slip.docx",
                blocks=[{"rows": [list(map(str, r)) for r in body]}],
            )
            for item in (ledger, note):
                proof = call(
                    "extract", [item], document={"table": {"columns": columns}}
                )
                assert [row["cells"]["Quantity"]["value"] for row in proof["rows"]] == [
                    16,
                    284,
                ]
            print(
                "Mixed native/scan PDF to independently re-read Word and Excel verified"
            )
    else:
        print("Missing Poppler tools, PDF checks skipped", capabilities["pdf"])


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--host", type=Path, required=True)
    parser.add_argument("--batch", type=int, choices=[8, 150, 200], default=0)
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
                            args.batch,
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
