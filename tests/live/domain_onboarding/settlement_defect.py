"""Inspect a reported archive in a separate Host before A23 rejection or adoption."""

import base64
import json
import os
import subprocess
import sys
from pathlib import Path

import engineering_trial as trial
from engineering_approval import digest
from engineering_trial import load, write
from settlement_fault import REPAIR
from settlement_sender import DEFECT
from settlement_trial import FIELDS, sha


def fixture(count):
    from report_samples import generator

    assert count in (12, 13, 20)
    base = REPAIR / "isolated-cases"
    sub = f"{count}-groups"
    folder = base / sub
    day = "2026-12-21"
    keys = [f"工区{i:02}" for i in range(count)]
    if not folder.exists():
        generator.create_case(
            base,
            sub,
            (
                day,
                [("施工", key, 7.75) for key in reversed(keys)],
                [("施工", key, 1.25) for key in keys],
                [["施工", key, 7, 1.5, 4.67] for key in keys],
                [count * 7, count * 1.5],
            ),
        )
    return day, folder


def check_archive(directory, client, signed):
    src = load(REPAIR / "sender.json")
    proof = signed["report"]["package"]
    ref = proof["archive"]
    assert ref["project_id"] == src["project_id"]
    assert (
        proof["commit"]
        == load(REPAIR / "candidate-proof.json")["instances"][0]["candidate"]
    )
    with client.request("/materials/content", {**src, "reference": ref}) as response:
        binary = response.read()
    assert sha_bytes(binary) == ref["sha256"] == proof["archive_sha256"]
    path = directory / "reported.zip"
    if path.exists():
        assert sha(path) == ref["sha256"]
    else:
        path.write_bytes(binary)
    checked = client.call("domain.review", archive=base64.b64encode(binary).decode())
    assert checked["review_digest"] == proof["review_digest"]
    assert checked["signature"] == proof["signature"]
    assert checked["signature"]["status"] == "trusted"
    return path


def sha_bytes(value):
    from hashlib import sha256

    return sha256(value).hexdigest()


def execute(directory, archive, groups, *, faulty):
    day, cases = fixture(groups)
    check = directory / f"{groups}-groups"
    check.mkdir(mode=0o700, exist_ok=True)
    expected = cases / "预期日报.xlsx"
    sdk = Path(os.environ["P5_SDK"]).resolve()
    body = {
        "host": os.environ["P5_HOST"],
        "day": day,
        "plan": load(REPAIR / "samples/public/final.json"),
        "materials": [
            trial.material(name, (cases / name).read_bytes()) for name in FIELDS
        ],
        "expected": trial.material(expected.name, expected.read_bytes()),
        "archive": str(archive),
        "trust": {
            "key_id": "construction-daily-key",
            "publisher": "construction-daily",
            "public_key": (REPAIR / "host/publisher.ed25519.pub").read_text().strip(),
        },
    }
    invocation = subprocess.run(
        [sys.executable, "-B", sdk / "lib/materials/trial.py"],
        input=json.dumps(body).encode(),
        stdout=subprocess.PIPE,
        timeout=180,
        check=True,
    )
    evidence = json.loads(invocation.stdout)
    output = evidence.get("result", {}).pop("output_base64", None)
    key = digest(evidence)
    write(check / (key + ".json"), evidence)
    if faulty and groups > 12:
        assert not evidence["ok"] and output is None
        message = evidence["error"]
        assert message["location"] == "render"
        assert "全部分组" in message["message"], message
    else:
        assert evidence["ok"], evidence.get("error")
        result = evidence["result"]
        oracle = result["trial"]["comparison"]
        assert oracle["verified"] and oracle["expected_sha256"] == sha(expected)
        assert oracle["checked_cells"] == 6 + groups * 5
        actual = base64.b64decode(output)
        assert oracle["actual_sha256"] == result["sha256"] == sha_bytes(actual)
        (check / (key + ".xlsx")).write_bytes(actual)
    return {"digest": key, "verified": evidence["ok"]}


def probe(client, ticket):
    assert trial.HOST == REPAIR / "host" and ticket["status"] == "reported"
    revision = ticket["request"]["revision"]
    assert revision in (2, 3)
    directory = REPAIR / ("returned-v" + str(revision))
    directory.mkdir(mode=0o700, exist_ok=True)
    archive = check_archive(directory, client, ticket)
    result = {
        "id": ticket["id"],
        "root": ticket["root"],
        "target": ticket["target_root"],
        "report_digest": ticket["report_digest"],
        "archive": sha(archive),
        "request": ticket["request"],
        "cases": {
            str(i): execute(directory, archive, i, faulty=revision == 2)
            for i in (12, 13, 20)
        },
    }
    if revision == 2:
        result["defect"] = DEFECT
        snapshot = load(REPAIR / "candidate-proof.json")
        path = directory / "candidate-proof.json"
        if path.exists():
            assert load(path) == snapshot
        else:
            write(path, snapshot)
    else:
        assert (
            load(directory / "final-prs.json")["instances"]
            == load(REPAIR / "candidate-proof.json")["instances"]
        )
        frozen = load(REPAIR / "returned-v2/verified.json")
        assert (
            result["archive"] != frozen["archive"]
            and result["target"] != frozen["target"]
        )
        assert result["request"]["data"]["repair_of"] == {
            "delegation_id": frozen["id"],
            "report_digest": frozen["report_digest"],
            "defect": frozen["defect"],
        }
        assert result["request"]["data"] == {
            **frozen["request"]["data"],
            "request_revision": 3,
            "repair_of": result["request"]["data"]["repair_of"],
        }
    write(directory / "verified.json", result)
    print("Reviewed", revision, digest(result), result["cases"])
