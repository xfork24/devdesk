#!/usr/bin/env python3
"""S2 and C5, using the website HTTP boundary and a loopback OCR provider.

A private Host config binds a separate Ed25519 public key to each OCR engine.
The provider or a trusted importer writes <original Idempotency-Key>.json to
the configured private receipt_directory. Its two fields are payload (exact
JSON string) and signature (standard base64 Ed25519 over UTF-8 bytes of
"devdesk-ocr-receipt-v1\\n" followed by payload). The receipt binds request_id,
provider, model, revision, status (charged or not_charged), and charged_micros.
The website cannot create or submit those receipts. No real image, user,
external credential or billable service is involved in this test.
"""

import argparse
import hashlib
import io
import json
import os
import shlex
import sys
import tempfile
import threading
import time
from contextlib import contextmanager
from pathlib import Path
from urllib import parse, request

from domain_services import (
    REPORT,
    ROOT,
    Client,
    Website,
    activate,
    grants,
    start,
    stop,
    uid,
    wait,
)
from material_v4 import evaluate, scores
from openpyxl import load_workbook
from service_ocr_provider import Provider, page

HEADERS = [
    "pile-Id-1",
    "pile-Id-2",
    "pile-Id-3",
    "installation-load",
    "final-penetration",
    "temp-comp/blow",
    "set/last-10-blows",
]
DAY = "2026-12-15"


class SiteSession:
    """One browser-equivalent website session. No Host key or dataset access."""

    def __init__(self, site, user):
        self.url = site.url
        self.cookie = "demo=" + site.logins[user]

    def fetch(self, path, data=None, **params):
        target = self.url + path + "?" + parse.urlencode({"service": REPORT, **params})
        req = request.Request(
            target, data=data, headers={"Cookie": self.cookie, "Origin": self.url}
        )
        with request.urlopen(req, timeout=90) as response:
            return response.read()

    def rpc(self, method, **params):
        return json.loads(self.fetch("/api/" + method, json.dumps(params).encode()))

    def download(self, snap, file_id):
        item = next(f for f in snap["files"] if f["file_id"] == file_id)
        body = self.fetch(
            "/file",
            request_id=snap["request_id"],
            file_id=file_id,
            revision=item["revision"],
        )
        assert hashlib.sha256(body).hexdigest() == item["sha256"]
        assert len(body) == item["size"]
        return body

    def submit(self, *images, mode="none", profile="mixed"):
        ids = []
        for picture in images:
            file = json.loads(
                self.fetch("/upload", picture, name="record.png", key=uid())
            )
            assert file["sha256"] == hashlib.sha256(picture).hexdigest()
            ids.append(file["file_id"])
        receipt = self.rpc(
            "submit",
            request_key=uid(),
            files=ids,
            input={"day": DAY, "profile": profile},
            interaction_mode=mode,
        )
        return receipt["request_id"]

    def respond(self, snap, action, answer):
        prompt = snap["interaction"]
        extra = (
            {"sha256": prompt["data"]["sha256"]} if "sha256" in prompt["data"] else {}
        )
        self.rpc(
            "respond",
            request_id=snap["request_id"],
            command_id=uid(),
            interaction_id=prompt["interaction_id"],
            revision=prompt["revision"],
            action=action,
            answer=answer,
            **extra,
        )


@contextmanager
def serving(server):
    with server:
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            yield server
        finally:
            server.shutdown()
            thread.join(timeout=5)


class Host:
    """Use the existing clean launch environment, injecting only a disposable OCR config."""

    def __init__(self, args, root, provider):
        self.dataset = root / "dataset"
        self.config = root / "ocr.json"
        self.config.touch(mode=0o600)
        self.config.write_text('{"projects":{}}')
        self.launcher = root / "start"
        self.launcher.write_text(
            "#!/bin/sh\n"
            f"export DEVDESK_OCR_CONFIG={shlex.quote(str(self.config))}\n"
            f"export DEVDESK_OCR_KEY_SERVICE={provider.token}\n"
            f"export DEVDESK_PYTHON={shlex.quote(sys.executable)}\n"
            f"export DEVDESK_SDK={shlex.quote(str(ROOT / 'sdk/domain'))}\n"
            f'exec {shlex.quote(str(args.host.resolve()))} "$@"\n'
        )
        self.launcher.chmod(0o700)
        self.out = args.out.resolve()
        self.process = None
        self.users = {}
        self.boot = 0

    def restart(self):
        self.close()
        self.boot += 1
        log = self.out / f"host-{self.boot}"
        log.mkdir(parents=True, exist_ok=True)
        self.process, origin = start(self.launcher, self.dataset, None, log)
        for services in self.users.values():
            services[REPORT].origin = origin
        return origin

    def close(self):
        if self.process:
            stop(self.process)
            self.process = None


def check_book(body, expected):
    workbook = load_workbook(io.BytesIO(body), read_only=True, data_only=False)
    try:
        assert workbook.sheetnames == [DAY]
        sheet = workbook[DAY]
        rows = [list(row) for row in sheet.values]
        assert rows == [HEADERS, *expected], rows
        assert sheet["F2"].data_type == "n" and sheet["F2"].value == 0
    finally:
        workbook.close()


def capture(out, label, snapshot):
    (out / (label + ".json")).write_text(
        json.dumps(snapshot, indent=2, ensure_ascii=False) + "\n"
    )


def s2(host, provider, project, sessions):
    alice, editor, manager = sessions
    rid = alice.submit(page(), page(unavailable=True))
    direct = wait(alice, rid, ["completed"])
    result = direct["result"]
    assert result["reviewed"] is False and result["rows"] == 2
    assert not direct["decisions"] and not direct["interaction"]
    raw = alice.download(direct, result["workbook_file_id"])
    check_book(raw, [["AB-101", None, "AB-103", None, 33.5, 0, None], [None] * 7])
    (host.out / "direct.xlsx").write_bytes(raw)
    detail = json.loads(alice.download(direct, result["detail_file_id"]))
    capture(host.out, "direct", direct)
    capture(host.out, "direct-fields", detail)
    fields = detail["fields"]
    assert len(fields) == 14 and detail["rows"][1]["issue"] == "unknown_layout"
    assert [item["cell"] for item in fields] == [
        f"{col}{row}" for row in (2, 3) for col in "ABCDEFG"
    ]
    assert [f["raw_confidence"] for f in fields[:7]] == [
        0.72,
        0.4,
        None,
        0.99,
        0.96,
        0.9,
        None,
    ]
    assert [f["issue"] for f in fields[:7]] == [
        "low_confidence",
        "disagreement",
        "missing_score",
        "invalid_value",
        None,
        None,
        "missing",
    ], fields[:7]
    assert all(f["rect"] and f["threshold"] == 0.9 for f in fields[:7])
    assert all(f["value"] is None for f in fields[7:])
    assert all(f["decision"] is None for f in fields)
    failed = wait(alice, alice.submit(page(unavailable=True)), ["failed"])
    assert failed["result"] is None and not any(
        f["kind"] == "final" for f in failed["files"]
    )
    capture(host.out, "no-usable-fields", failed)

    # The reference table covers printed samples, not the report's handwritten stratum.
    # The original scores must survive, with no fallback presented as calibrated.
    table = evaluate({"samples": scores(), "min_samples": 2})["table"]
    provider.config(project, host.config, calibration=table)
    rid = alice.submit(page(), mode="interactive")
    review = wait(alice, rid, ["waiting_interaction"])
    first = review["interaction"]
    assert first["role"] == "reviewer"
    original = first["data"]["fields"]
    assert original[0]["raw_confidence"] == 0.72
    assert all(f["confidence"] is None for f in original)
    capture(host.out, "review-1", review)
    editor.respond(
        review,
        "confirm",
        {
            "changes": [
                {"cell": "B2", "value": "AB-104"},
                {"cell": "D2", "value": "2300 kN"},
                {"cell": "G2", "value": None},
            ]
        },
    )
    draft = wait(alice, rid, ["waiting_interaction"])
    before = draft["interaction"]["data"]
    workbook1 = manager.download(draft, before["file_id"])
    check_book(workbook1, [["AB-101", "AB-104", "AB-103", 2300, 33.5, 0, None]])
    (host.out / "draft-1.xlsx").write_bytes(workbook1)
    manager.respond(draft, "return", {"reason": "Recheck the second pile ID"})
    again = wait(alice, rid, ["waiting_interaction"])
    assert again["interaction"]["role"] == "reviewer"
    assert again["interaction"]["data"]["fields"][1]["value"] == "AB-104"
    editor.respond(again, "confirm", {"changes": [{"cell": "B2", "value": "AB-102"}]})
    final_draft = wait(alice, rid, ["waiting_interaction"])
    after = final_draft["interaction"]["data"]
    workbook2 = manager.download(final_draft, after["file_id"])
    assert before["sha256"] != after["sha256"] and workbook2 != workbook1
    check_book(workbook2, [["AB-101", "AB-102", "AB-103", 2300, 33.5, 0, None]])
    manager.respond(final_draft, "approve", {"reason": "Checked both revisions"})
    done = wait(alice, rid, ["completed"])
    result = done["result"]
    assert result["reviewed"] and result["certificate"]["digest"] == after["sha256"]
    assert alice.download(done, result["workbook_file_id"]) == workbook2
    approved = json.loads(alice.download(done, result["detail_file_id"]))
    assert approved["calibration"] == table["version"]
    assert approved["fields"][1]["raw_confidence"] == 0.4
    assert (
        approved["fields"][1]["value"] == "AB-102"
        and approved["fields"][6]["decision"] == "blank"
    )
    assert [d["action"] for d in approved["decisions"]] == [
        "confirm",
        "return",
        "confirm",
        "approve",
    ]
    (host.out / "approved.xlsx").write_bytes(workbook2)
    capture(host.out, "approved", done)
    capture(host.out, "approved-fields", approved)
    print(
        "S2 direct, empty batch, calibration fallback, return and signed readback passed",
        flush=True,
    )


def pending(alice, rid, timeout=15):
    deadline = time.monotonic() + timeout
    while True:
        snap = alice.rpc("get", request_id=rid)
        assert snap["status"] == "cancelling", snap
        if snap["pending"] == "receipt_unknown":
            assert not snap["result"] and not snap["decisions"]
            return snap
        if time.monotonic() >= deadline:
            raise AssertionError(snap)
        time.sleep(0.1)


def c5(host, provider, alice):
    delayed = []
    for i in range(2):
        provider.received.clear()
        rid = alice.submit(page(), profile="delayed")
        assert provider.received.wait(timeout=45), alice.rpc("get", request_id=rid)
        route, key = provider.calls[-1]
        assert route == "/delayed"
        delayed.append((rid, key))
        alice.rpc(
            "cancel",
            request_id=rid,
            command_id=uid(),
            reason="Cancel while provider holds response",
        )
        capture(host.out, f"cancel-pending-{i}", pending(alice, rid))
    (first, key), (other, other_key) = delayed
    assert key != other_key
    host.restart()
    provider.release.set()
    # A modified signature and a valid proof for the wrong request must both leave
    # cancellation pending beyond the scheduler's one-second reconciliation tick.
    provider.attest(key, corrupt=True)
    provider.attest(other_key, actual=key)
    time.sleep(2.2)
    for rid, _ in delayed:
        pending(alice, rid)
    provider.attest(key)
    reconciled = wait(alice, first, ["cancelled"], timeout=20)
    assert not any(f["kind"] == "final" for f in reconciled["files"])
    effects = [e for e in reconciled["effects"] if e["usage"].get("reconciled")]
    assert len(effects) == 1 and effects[0]["usage"]["charged_micros"] == 5
    assert effects[0]["usage"]["receipt_count"] == 1
    capture(host.out, "reconciled", reconciled)
    capture(
        host.out,
        "valid-receipt",
        json.loads((provider.receipts / (key + ".json")).read_text()),
    )
    capture(host.out, "receipt-verifier", {"public_key": provider.public})
    host.restart()
    assert alice.rpc("get", request_id=first)["status"] == "cancelled"
    capture(host.out, "wrong-receipt", pending(alice, other))
    assert [v for path, v in provider.calls if path == "/delayed"] == [key, other_key]
    print(
        "C5 two restarts, no resubmission, invalid receipts denied, valid charge recorded; unmatched control still pending",
        flush=True,
    )


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument(
        "--host", type=Path, default=ROOT / "target/release/devdesk-host"
    )
    parser.add_argument("--report", type=Path, required=True)
    parser.add_argument("--out", type=Path, default=ROOT / "review/domain-services/ocr")
    parser.add_argument("--case", choices=["s2", "c5", "all"], default="all")
    args = parser.parse_args()
    os.environ.pop("DEVDESK_TEST_SESSION_COOKIE", None)
    with (
        tempfile.TemporaryDirectory(prefix="service-ocr-") as tmp,
        serving(Provider(Path(tmp))) as provider,
    ):
        host = Host(args, Path(tmp), provider)
        try:
            admin = Client(host.restart(), timeout=90)
            target = activate(admin, args.report.resolve(), REPORT)
            project = target["project_id"]
            provider.config(project, host.config)
            host.users = grants(admin, {REPORT: target})
            del admin
            with serving(Website(host.users)) as site:
                clients = [
                    SiteSession(site, who) for who in ("alice", "editor", "manager")
                ]
                if args.case in ("s2", "all"):
                    s2(host, provider, project, clients)
                if args.case in ("c5", "all"):
                    c5(host, provider, clients[0])
                keys = [key for _, key in provider.calls]
                assert len(keys) == len(set(keys))
                capture(host.out, "calls", provider.calls)
        finally:
            provider.release.set()
            host.close()


if __name__ == "__main__":
    main()
