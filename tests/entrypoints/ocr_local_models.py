"""Live acceptance and benchmark of the local OCR model extensions through the Host.

Starts a disposable Host with the L1 extensions `ocr.local/1` (GLM-OCR) and
`ocr.lighton/1` (LightOnOCR-3) enabled, then reads the pile-driving record's
labelled fields through the platform capability (`material.process recognize`)
once per selected OCR profile, Tesseract included, and compares them.

Needs a local Ollama on 127.0.0.1:11434 with both models pulled:

    ollama pull glm-ocr:latest
    ollama pull maternion/LightOnOCR-3:4b
    python tests/entrypoints/ocr_local_models.py --host target/debug/devdesk-host

No credentials; crops stay on loopback.

Expected values: the nine in GIVEN come from the requester (the request text in
tests/e2e/pile_driving/submit.py). The other 43 were transcribed from the image by
the author of this script, and the requester confirmed each against its crop on
2026-12-22. This is one record, and the LightOnOCR prompt and the output cleanup
were tuned on it, so the scores compare the engines on this form only.
"""

import argparse
import base64
import hashlib
import json
import os
import re
import secrets
import statistics
import subprocess
import sys
import tempfile
import threading
import time
import unicodedata
import urllib.parse
import urllib.request
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from uuid import uuid4

from domain_client import Client
from report_materials import ROOT, material

IMAGE = ROOT / "tests/e2e/pile_driving/inputs/pile-record-SB07-19.png"
MODELS = {
    "ocr.local": ("glm-ocr:latest", "ocr.local/1"),
    "ocr.lighton": ("maternion/LightOnOCR-3:4b", "ocr.lighton/1"),
}
PROFILES = ("ocr.local", "ocr.lighton", "tesseract")
# Boxes are pixels of the record scaled to 811x1200; the Host gets normalized rects.
W, H = 811, 1200
# The blow-count table's top rule and row height, measured on the image.
ROW0, STEP = 258, 18.4


def row(i):
    """Blow-count table row i (0 is 0.5 m), rule to rule: no digits of the next row."""
    return int(ROW0 + i * STEP), int(ROW0 + (i + 1) * STEP) + 2


def table(x0, x1, cells):
    return [
        ("hw_table", f"blow_{depth}", (x0, row(i)[0], x1, row(i)[1]), value)
        for i, depth, value in cells
    ]


FIELDS = [
    ("hw_header", "location", (140, 86, 300, 110), "N3D2"),
    ("hw_header", "pilecap", (140, 112, 310, 140), "SB 07-19"),
    ("hw_header", "pile_size", (140, 140, 280, 161), "300X300"),
    ("hw_header", "hammer", (140, 165, 330, 192), "360 MM/14T"),
    ("hw_header", "rig", (425, 140, 510, 165), "XL 02"),
    ("hw_header", "block_no", (425, 168, 510, 192), "N3D2"),
    ("hw_header", "date", (615, 84, 757, 108), "27/10/2026"),
    ("hw_header", "time_start", (605, 116, 740, 137), "09:10"),
    ("hw_header", "time_end", (605, 145, 740, 166), "10:10"),
    ("hw_header", "length_used", (605, 172, 790, 197), "12+12+10=34m"),
    ("hw_detail", "pile1_id", (560, 566, 800, 592), "TTF3-21940(CL)"),
    ("hw_detail", "cast1", (570, 593, 730, 612), "29-07-26"),
    ("hw_detail", "pile2_id", (560, 640, 800, 668), "TTF3-21937(CL)"),
    ("hw_detail", "cast2", (570, 668, 730, 687), "29-07-26"),
    ("hw_detail", "pile3_id", (560, 714, 800, 742), "TTF3-23316(CL)"),
    ("hw_detail", "cast3", (570, 742, 730, 760), "30-07-26"),
    ("hw_detail", "pile_top", (680, 296, 772, 318), "5.759"),
    ("hw_detail", "ground", (703, 388, 772, 412), "5.259"),
    ("hw_detail", "cutoff", (703, 428, 772, 450), "5.134"),
    ("hw_detail", "install_load", (200, 795, 420, 818), "2300 KN"),
    ("hw_detail", "final_pen", (200, 832, 420, 856), "33.5m"),
    ("hw_detail", "temp_comp", (200, 866, 420, 892), "21 mm"),
    ("hw_detail", "set_last10", (200, 901, 420, 928), "66 mm"),
    *table(
        86,
        142,
        [
            (0, "0.5", "2"),
            (4, "2.5", "11"),
            (9, "5", "30"),
            (12, "6.5", "51"),
            (18, "9.5", "105"),
            (19, "10", "120"),
            (23, "12", "168"),
            (27, "14", "205"),
        ],
    ),
    *table(
        200,
        257,
        [
            (0, "14.5", "213"),
            (7, "18", "345"),
            (9, "19", "380"),
            (13, "21", "495"),
            (17, "23", "601"),
            (20, "24.5", "651"),
            (25, "27", "769"),
            (27, "28", "824"),
        ],
    ),
    *table(
        314,
        373,
        [
            (0, "28.5", "851"),
            (2, "29.5", "950"),
            (6, "31.5", "1246"),
            (8, "32.5", "1341"),
            (10, "33.5", "1473"),
        ],
    ),
    ("printed", "title", (255, 46, 560, 63), "RC PILE DRIVING RECORD"),
    (
        "printed",
        "project",
        (160, 62, 590, 79),
        "Construction of Container Berth and Stacking Yards for Tuas Phase 2",
    ),
    ("printed", "label_load", (28, 797, 165, 815), "Installation Load (kN)"),
    ("printed", "label_pen", (28, 836, 150, 853), "Final Penetration"),
    ("printed", "details", (487, 543, 585, 558), "Details of Rc Pile"),
    ("printed", "name", (603, 1101, 811, 1119), "Ng Yue Chao"),
    ("printed", "company", (655, 1146, 762, 1163), "Corporation Limited"),
    ("printed", "location_label", (28, 90, 120, 106), "Location of work:"),
]
# Values the requester stated for this record; spaces and the "(CL)" note written
# after a pile ID are not part of them.
GIVEN = {
    "location": "N3D2",
    "pilecap": "SB07-19",
    "pile1_id": "TTF3-21940",
    "pile2_id": "TTF3-21937",
    "pile3_id": "TTF3-23316",
    "install_load": "2300KN",
    "final_pen": "33.5m",
    "temp_comp": "21mm",
    "set_last10": "66mm",
}
CATEGORIES = {
    "hw_header": "手写表头",
    "hw_detail": "手写桩信息/标高",
    "hw_table": "手写锤击数表格",
    "printed": "印刷文字",
}


def norm(text):
    """Case, spacing and the multiplication sign do not count as errors."""
    text = unicodedata.normalize("NFKC", text).replace("×", "x").upper()
    return re.sub(r"\s+", "", text)


def distance(a, b):
    previous = list(range(len(b) + 1))
    for i, ca in enumerate(a, 1):
        current = [i]
        for j, cb in enumerate(b, 1):
            current.append(
                min(previous[j] + 1, current[j - 1] + 1, previous[j - 1] + (ca != cb))
            )
        previous = current
    return previous[-1]


def regions(batch):
    return [
        {
            "key": key,
            "rect": [
                round(x0 / W, 4),
                round(y0 / H, 4),
                round((x1 - x0) / W, 4),
                round((y1 - y0) / H, 4),
            ],
        }
        for _, key, (x0, y0, x1, y1), _ in batch
    ]


def upload(client, scope, item):
    """Seal a material in the Host's upload chunks (the record is over one chunk)."""
    content = base64.b64decode(item["content_base64"])
    begun = client.call(
        "material.begin",
        **scope,
        command_id=uuid4().hex,
        name=item["name"],
        sha256=item["sha256"],
        size=len(content),
        purpose="input",
    )
    offset, size = 0, begun["chunk_size"]
    while offset < len(content):
        chunk = content[offset : offset + size]
        query = urllib.parse.urlencode(
            {
                **scope,
                "upload_id": begun["upload_id"],
                "sha256": hashlib.sha256(chunk).hexdigest(),
                "offset": offset,
            }
        )
        request = urllib.request.Request(
            client.origin + "/materials/chunk?" + query,
            data=chunk,
            headers={"Content-Type": "application/octet-stream"},
        )
        with client.http.open(request, timeout=20) as response:
            offset = json.load(response)["offset"]
    return client.call("material.commit", **scope, upload_id=begun["upload_id"])


def ollama_digests():
    with urllib.request.urlopen(
        "http://127.0.0.1:11434/api/tags", timeout=5
    ) as response:
        return {m["name"]: m["digest"] for m in json.load(response)["models"]}


def accept_options(options, profiles):
    """Every tested extension is offered as a profile of its own, ready, pinned to the
    model digest the local service reports; `local` tries them first. A profile whose
    model is not pulled must not be offered as ready."""
    digests = ollama_digests()
    listed = {p["id"]: p for p in options["profiles"]}
    for profile, (model, reference) in MODELS.items():
        engines = listed[profile]["engines"]
        if profile not in profiles:
            assert model in digests or listed[profile]["status"] != "ready", listed[profile]
            continue
        assert listed[profile]["status"] == "ready", listed[profile]
        assert [(e["kind"], e["model"], e["extension"]) for e in engines] == [
            ("local_model", model, reference)
        ], engines
        assert engines[0]["revision"] == digests[model], engines
    chain = [(e["kind"], e.get("extension")) for e in listed["local"]["engines"]]
    offered = [("local_model", ref) for p, (_, ref) in MODELS.items() if p in profiles]
    assert [c for c in chain if c in offered] == offered, chain
    assert listed["tesseract"]["status"] == "ready", listed["tesseract"]


def accept_receipts(profile, page):
    """Every attempt used the profile's own engine and names it in its receipt."""
    for attempt in page["attempts"]:
        if profile == "tesseract":
            assert attempt["engine"] == "tesseract", attempt
            continue
        model, reference = MODELS[profile]
        assert (attempt["engine"], attempt["extension"], attempt["model"]) == (
            "local_model",
            reference,
            model,
        ), attempt
        assert re.fullmatch(r"[0-9a-f]{64}", attempt["revision"]), attempt
    for region in page["regions"]:
        if region["text"] and profile != "tesseract":
            assert region["confidence_source"] == "token_min", region


def read_all(call, pin, profile, revision, batches):
    """One recognize call per batch of at most 12 regions; returns per-field rows."""
    rows, calls = [], []
    for batch in batches:
        started = time.monotonic()
        result = call(
            "recognize",
            [pin],
            regions=regions(batch),
            ocr={"profile": profile, "policy_revision": revision},
        )
        calls.append(time.monotonic() - started)
        page = result["materials"][0]
        # A page none of whose regions were read carries an error; its fields count as empty.
        assert page["attempts"], page
        accept_receipts(profile, page)
        elapsed = {}
        for attempt in page["attempts"]:
            elapsed[attempt["key"]] = elapsed.get(attempt["key"], 0) + (
                attempt.get("elapsed_ms") or 0
            )
        read = {r["key"]: r for r in page["regions"]}
        for category, key, _, want in batch:
            got = read[key]["text"]
            rows.append(
                {
                    "category": category,
                    "key": key,
                    "want": want,
                    "got": got,
                    "exact": norm(got) == norm(want),
                    "edits": distance(norm(got), norm(want)),
                    "chars": len(norm(want)),
                    "confidence": read[key]["confidence"],
                    "elapsed_ms": elapsed.get(key),
                }
            )
    return rows, calls


def given_hits(rows):
    """Fields read as the requester stated them, a trailing "(...)" note aside."""
    read = {r["key"]: re.sub(r"\(.*$", "", norm(r["got"])) for r in rows}
    return sum(read[key] == norm(want) for key, want in GIVEN.items())


def summarize(rows):
    hits = sum(r["exact"] for r in rows)
    chars = sum(r["chars"] for r in rows)
    confident = [r for r in rows if r["confidence"] is not None]
    wrong_but_sure = sum(
        1 for r in confident if not r["exact"] and r["confidence"] > 0.9
    )
    return {
        "fields": len(rows),
        "exact": hits,
        "exact_rate": round(hits / len(rows), 3),
        "cer": round(sum(r["edits"] for r in rows) / chars, 3),
        "empty": sum(1 for r in rows if not r["got"].strip()),
        "wrong_with_confidence_over_0_9": wrong_but_sure,
    }


class Relay:
    """Stands between the Host and the local OCR service, so an outage does not touch the service itself."""

    def __init__(self):
        self.port, self.server = 0, None

    def open(self):
        upstream = "http://127.0.0.1:11434"

        class Handler(BaseHTTPRequestHandler):
            def answer(self):
                body = self.rfile.read(int(self.headers.get("Content-Length") or 0)) or None
                request = urllib.request.Request(upstream + self.path, data=body, method=self.command,
                                                 headers={"Content-Type": "application/json"})
                with urllib.request.urlopen(request, timeout=120) as reply:
                    data = reply.read()
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(data)))
                self.end_headers()
                self.wfile.write(data)

            do_GET = do_POST = answer

            def log_message(self, *_):
                pass

        ThreadingHTTPServer.allow_reuse_address = True
        self.server = ThreadingHTTPServer(("127.0.0.1", self.port), Handler)
        self.port = self.server.server_port
        threading.Thread(target=self.server.serve_forever, daemon=True).start()

    def close(self):
        self.server.shutdown()
        self.server.server_close()


def outage(client, relay):
    """The engine stops: the call fails and says so. It returns: the same request succeeds."""
    scope = {"project_id": client.call("project.create", command_id=uuid4().hex, payload={"title": "OCR outage"})["id"]}
    pin = upload(client, scope, material(IMAGE.name, IMAGE.read_bytes()))
    policy = client.call("material.process", **scope, operation="ocr_options", materials=[], command_id=uuid4().hex)

    def read(command):
        return client.call("material.process", **scope, operation="recognize", materials=[pin], command_id=command,
                           regions=regions(FIELDS[1:2]), ocr={"profile": "ocr.local", "policy_revision": policy["policy_revision"]})

    before = read(uuid4().hex)["materials"][0]["regions"][0]["text"]
    assert before, "the engine read nothing before the outage"
    relay.close()
    command = uuid4().hex
    try:
        reply = read(command)
    except RuntimeError as error:
        print("停掉时：", error)
        assert "dependency_unavailable" in str(error), error
    else:
        raise AssertionError(f"an outage must not look like a result: {reply}")
    relay.open()
    for attempt in (command, uuid4().hex):
        after = read(attempt)["materials"][0]["regions"][0]["text"]
        assert after == before, (attempt, after, before)
    print("恢复后：同一请求和新请求都读出", after)


def exercise(client, rounds, profiles):
    project = client.call(
        "project.create",
        command_id=uuid4().hex,
        payload={"title": "OCR " + uuid4().hex},
    )["id"]
    scope = {"project_id": project}

    def call(operation="ocr_options", materials=None, **kwargs):
        return client.call(
            "material.process",
            **scope,
            operation=operation,
            materials=materials or [],
            command_id=uuid4().hex,
            **kwargs,
        )

    pin = upload(client, scope, material(IMAGE.name, IMAGE.read_bytes()))
    options = call()
    accept_options(options, profiles)
    # Without a selection `recognize` uses `local`, which tries GLM-OCR first.
    default = call("recognize", [pin], regions=regions(FIELDS[1:2]))
    first = default["materials"][0]["attempts"][0]
    assert (first["engine"], first.get("extension")) == (
        "local_model",
        "ocr.local/1",
    ), first
    revision = options["policy_revision"]
    batches = [FIELDS[i : i + 12] for i in range(0, len(FIELDS), 12)]
    report = {"fields": len(FIELDS), "rounds": rounds, "profiles": {}}
    for profile in profiles:
        # Warm-up: a cold model is loaded once before timing (see load_local_model).
        read_all(call, pin, profile, revision, [FIELDS[:1]])
        runs = [read_all(call, pin, profile, revision, batches) for _ in range(rounds)]
        rows = runs[-1][0]
        per_field = [
            r["elapsed_ms"] for rows_, _ in runs for r in rows_ if r["elapsed_ms"]
        ]
        stable = all(
            [r["got"] for r in rows_] == [r["got"] for r in rows] for rows_, _ in runs
        )
        report["profiles"][profile] = {
            "overall": summarize(rows),
            "given_exact": given_hits(rows),
            "by_category": {
                c: summarize([r for r in rows if r["category"] == c])
                for c in CATEGORIES
            },
            "latency": {
                "field_ms_median": round(statistics.median(per_field)),
                "field_ms_p90": round(
                    sorted(per_field)[int(0.9 * (len(per_field) - 1))]
                ),
                "page_s_mean": round(
                    statistics.mean(sum(calls) for _, calls in runs), 1
                ),
            },
            "same_text_every_round": stable,
            "rows": rows,
        }
    return report


def markdown(report):
    profiles = list(report["profiles"])
    names = {
        "ocr.local": "GLM-OCR 0.9B",
        "ocr.lighton": "LightOnOCR-3 4B",
        "tesseract": "Tesseract 5",
    }
    head = "| 指标 | " + " | ".join(f"{names[p]} (`{p}`)" for p in profiles) + " |"
    lines = [head, "|---|" + "---|" * len(profiles)]

    def line(label, fn):
        lines.append(
            f"| {label} | "
            + " | ".join(fn(report["profiles"][p]) for p in profiles)
            + " |"
        )

    line(
        "完全正确",
        lambda r: (
            f"{r['overall']['exact']}/{r['overall']['fields']}"
            f" ({r['overall']['exact_rate']:.0%})"
        ),
    )
    line("需求方给定真值的字段", lambda r: f"{r['given_exact']}/{len(GIVEN)}")
    for c, label in CATEGORIES.items():
        line(
            f"　{label}",
            lambda r, c=c: (
                f"{r['by_category'][c]['exact']}/{r['by_category'][c]['fields']}"
            ),
        )
    line("字符错误率 CER", lambda r: f"{r['overall']['cer']:.1%}")
    line("空结果", lambda r: str(r["overall"]["empty"]))
    line(
        "错读但置信度>0.9",
        lambda r: str(r["overall"]["wrong_with_confidence_over_0_9"]),
    )
    line("单字段耗时中位数", lambda r: f"{r['latency']['field_ms_median']} ms")
    line("单字段耗时 P90", lambda r: f"{r['latency']['field_ms_p90']} ms")
    line(
        f"整套 {report['fields']} 字段耗时",
        lambda r: f"{r['latency']['page_s_mean']} s",
    )
    line("多轮结果一致", lambda r: "是" if r["same_text_every_round"] else "否")
    detail = [
        "",
        "| 字段 | 标准答案 | " + " | ".join(names[p] for p in profiles) + " |",
        "|---|---|" + "---|" * len(profiles),
    ]
    keyed = {p: {r["key"]: r for r in report["profiles"][p]["rows"]} for p in profiles}
    for _, key, _, want in FIELDS:
        cells = []
        for p in profiles:
            r = keyed[p][key]
            mark = "✅" if r["exact"] else "❌"
            text = r["got"].replace("|", "\\|").replace("\n", " ")[:40] or "（空）"
            conf = "" if r["confidence"] is None else f" {r['confidence']:.2f}"
            cells.append(f"{mark} `{text}`{conf}")
        detail.append(f"| {key} | `{want}` | " + " | ".join(cells) + " |")
    return "\n".join(lines + detail)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--host", type=Path, required=True)
    parser.add_argument("--rounds", type=int, default=2)
    parser.add_argument("--out", type=Path)
    parser.add_argument("--profiles", nargs="+", choices=PROFILES, default=list(PROFILES),
                        help="leave out a profile whose model is not on this machine")
    parser.add_argument("--outage", action="store_true", help="stop and restore the engine instead of comparing models")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="ocr-local-") as tmp:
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
        )
        relay = Relay()
        if args.outage:
            relay.open()
            env["DEVDESK_LOCAL_OCR_ENDPOINT"] = f"http://127.0.0.1:{relay.port}/api/chat"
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
                    if origin and args.outage:
                        outage(Client(origin[0], timeout=120), relay)
                        return
                    if origin:
                        report = exercise(Client(origin[0], timeout=120), args.rounds, args.profiles)
                        if args.out:
                            args.out.write_text(
                                json.dumps(report, ensure_ascii=False, indent=2)
                            )
                        print(markdown(report))
                        return
                    time.sleep(0.1)
                raise RuntimeError(log.read_text()[-800:])
            finally:
                host.terminate()
                try:
                    host.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    host.kill()
                    host.wait()


if __name__ == "__main__":
    main()
