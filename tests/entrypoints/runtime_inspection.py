"""Real packaged equipment inspection using a disposable Host and loopback GLM-OCR.

Run with Python dependencies from sdk/domain/lib/materials/requirements.txt on
macOS. The sample is drawn from the public template only. No holdout or user
data is read. Keep the signed service's ocr.local/1 restriction throughout.
"""

import argparse
import json
import os
import random
import runpy
import tempfile
from hashlib import sha256
from io import BytesIO
from pathlib import Path
from zipfile import ZipFile

from domain_services import ROOT, Client, activate, grants, start, stop, uid, wait
from openpyxl import load_workbook

SERVICE = "equipment-inspection.daily-report"
DATE = "2026-12-21"


def sample(out, seed):
    template = runpy.run_path(
        str(ROOT / "tests/e2e/onboarding/cases/equipment_inspection/samples.py")
    )
    rng = random.Random(seed)
    fields = template["FIELDS"]
    sheet = {
        "values": template["values"](rng),
        "scale": 1.0,
        "jitter": [(rng.randint(0, 10), rng.randint(-3, 3)) for _ in fields],
    }
    image = out / "inspection-sheet-A.png"
    template["draw"](image, sheet)
    expected = {key: value.replace(" ", "") for key, value in sheet["values"].items()}
    return image, fields, expected


def pending_cells(review, expected):
    data = review["data"]
    (row,) = data["rows"]
    assert row["values"] == expected, row
    cells = data["cells"]
    assert sorted(c["field"] for c in cells) == sorted(expected)
    pending = {
        c["field"] for c in cells if c["confidence"] is None or c["confidence"] <= 0.9
    }
    keys = [c["key"] for c in data["keys"]]
    assert pending and sorted(row["pending"]) == sorted(pending)
    assert sorted(keys) == sorted(f"0:{field}" for field in pending)
    assert data["prefill"]["values"] == {f"0:{k}": expected[k] for k in pending}
    return keys


def check(out, client, snapshot, seq, status, fields, expected):
    result = snapshot["result"]
    assert (result["sequence"], result["status"]) == (seq, status)
    assert result["rows"] == [{"file": 0, "row": 0, "values": expected}], result["rows"]
    assert sorted(cell["field"] for cell in result["cells"]) == sorted(expected)
    file_id = result["report"]
    item = next(item for item in snapshot["files"] if item["file_id"] == file_id)
    assert item["name"] == f"inspection-{DATE}-{seq:02}.xlsx"
    with client.stream(
        "file",
        request_id=snapshot["request_id"],
        file_id=file_id,
        revision=item["revision"],
    ) as response:
        data = response.read()
    assert sha256(data).hexdigest() == item["sha256"]
    book = load_workbook(BytesIO(data), read_only=True)
    try:
        assert book.sheetnames == ["Inspection"]
        assert list(book.active.values) == [
            tuple(title for title, _, _ in fields),
            tuple(expected[key] for _, key, _ in fields),
        ]
    finally:
        book.close()
    (out / item["name"]).write_bytes(data)
    return {
        "request": snapshot["request_id"],
        "sha256": item["sha256"],
        "sequence": seq,
        "status": status,
        "verified_fields": len(fields),
    }


def run(args):
    out = args.out.resolve()
    out.mkdir(exist_ok=True, parents=True)
    os.environ.pop("DEVDESK_TEST_SESSION_COOKIE", None)
    with ZipFile(args.report) as archive:
        manifest = json.loads(archive.read("manifest.json"))
    service = next(s for s in manifest["services"] if s["id"] == SERVICE)
    assert service["ocr"] == ["ocr.local/1"]
    image, fields, expected = sample(out, args.seed)
    records = {
        "package": sha256(args.report.read_bytes()).hexdigest(),
        "service": SERVICE,
        "image": sha256(image.read_bytes()).hexdigest(),
        "seed": args.seed,
        "ocr": service["ocr"],
    }
    with tempfile.TemporaryDirectory(prefix="runtime-inspection-") as root:
        dataset = Path(root) / "data"
        host = args.host.resolve()
        process, origin = start(host, dataset, None, out)
        try:
            admin = Client(origin, timeout=90)
            project = activate(admin, args.report, SERVICE)
            client = grants(admin, {SERVICE: project})["alice"][SERVICE]
            uploaded = client.upload(image.name, image.read_bytes(), uid())

            def submit(mode, date=DATE):
                args = {
                    "request_key": uid(),
                    "input": {"inspection_date": date},
                    "files": [uploaded["file_id"]],
                    "interaction_mode": mode,
                }
                receipt = client.rpc("submit", **args)
                assert client.rpc("submit", **args) == receipt
                return receipt["request_id"]

            rid = submit("interactive")
            review = wait(client, rid, ["waiting_interaction"], timeout=180)[
                "interaction"
            ]
            assert review["role"] == "requester" and "confirm" in review["actions"]
            # Review actual values before confirming; never seed expected data in the reply.
            flagged = pending_cells(review, expected)
            records["pending"] = len(flagged)
            confirmed = dict(expected)
            corrections = {}
            if args.compare_cluster:
                previous = json.loads((args.compare_cluster / "inspection-cluster.json").read_text())
                storage = json.loads((args.compare_cluster / "inspection-storage.json").read_text())
                assert previous["image"] == records["image"]
                assert previous["request"] == storage["request_id"]
                assert storage["package"] == records["package"]
                assert previous["pending"] == len(flagged)
                field = previous["corrected"]
                assert f"0:{field}" in flagged
                confirmed[field] += "-R"
                corrections[f"0:{field}"] = confirmed[field]
            reply = {
                "command_id": uid(),
                "request_id": rid,
                "interaction_id": review["interaction_id"],
                "revision": review["revision"],
                "action": "confirm",
                "answer": {"values": corrections},
            }
            decision = client.rpc("respond", **reply)
            assert client.rpc("respond", **reply) == decision
            first = wait(client, rid, ["completed"])
            records["interactive"] = check(
                out, client, first, 1, "formal", fields, confirmed
            )
            if args.compare_cluster:
                assert records["interactive"]["sha256"] == previous["sha256"]
                records["identical_to_cluster"] = previous["request"]
            rejected = wait(client, submit("none", "2026-02-30"), ["failed"])
            assert rejected["error"]["code"] == "domain_handler_rejected"
            assert rejected["error"]["step"] == 0
            # The public failure is redacted. Check the specific reason on the Host.
            assert any(
                rejected["request_id"] in line and "点检日期不是有效日期" in line
                for line in (out / "host.log").read_text().splitlines()
            )
            records["rejected"] = rejected["request_id"]
            stop(process)
            (out / "host.log").replace(out / "before-restart.log")
            process, client.origin = start(host, dataset, None, out)
            second = wait(client, submit("none"), ["completed"], timeout=180)
            records["silent"] = check(out, client, second, 2, "draft", fields, expected)
            assert first["result"] == client.rpc("get", request_id=rid)["result"]
        finally:
            stop(process)
    summary = json.dumps(records, ensure_ascii=False, indent=2)
    (out / "inspection.json").write_text(summary + "\n")
    print(summary)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--host", type=Path, required=True)
    parser.add_argument("--report", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--seed", type=int, default=2604)
    parser.add_argument("--compare-cluster", type=Path,
                        help="Repeat suite D's correction and compare the exact workbook digest")
    run(parser.parse_args())
