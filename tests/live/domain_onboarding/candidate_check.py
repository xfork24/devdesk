"""Verify the actual H2 archive on another disposable Host before signing.

This verifier uses the sealed candidate without running a compiler. No test
material, response or result is copied to the pilot dataset.
"""

import base64
import hashlib
import json
import os
import subprocess
import tempfile
from pathlib import Path
from uuid import uuid4

from rsi_host import ROOT, write


def examples(full=False, scoped_subtotals=False):
    yield (
        "duplicate",
        (
            "2026-12-18",
            [("一", "A", 12), ("一", "A", 18), ("一", "小计", 30), ("一", "A", 12)],
            [("一", "A", 3), ("一", "A", 9)],
            [["一", "A", 42, 12, 3.5]],
            [42, 12],
        ),
    )
    keys = [f"Y{i:02d}" for i in range(20)]
    yield (
        "peak",
        (
            "2026-12-19",
            [("乙", key, 7) for key in reversed(keys)] * 25,
            [("乙", key, 8) for key in keys] * 25,
            [["乙", key, 175, 200, 0.88] for key in keys],
            [3500, 4000],
        ),
    )

    if scoped_subtotals:
        # A grouping label in the project column is not a work-area subtotal.
        yield (
            "subtotal-column",
            (
                "2026-12-21",
                [("总计", "A", 9), ("总计", "小计", 14)],
                [("总计", "A", 4), ("总计", "A", 0)],
                [["总计", "A", 9, 4, 2.25]],
                [9, 4],
            ),
        )

    if full:
        yield (
            "over-peak",
            (
                "2026-12-20",
                [("一", "A", 1)] * 501,
                [("一", "A", 1)] * 500,
                [["一", "A", 501, 500, 1]],
                [501, 500],
            ),
        )


def bound_candidate(release, digest, view):
    """Re-trials may rebuild byte-identical archives with different receipts."""
    runtime = view["runtime"]
    (step,) = [s for s in runtime["steps"] if s["step"] == "build"]
    assert step["status"] == "completed"
    key = f"build:{runtime['root_instance_id']}:{step['id']}"
    (record,) = [r for r in release["builds"] if r["key"] == key]
    candidate = record["value"]
    assert candidate["build_id"] == key and candidate["archive"]["sha256"] == digest
    return candidate


def run(out, client, case, release, output, *, verify_batches=None):
    import release_smoke
    from intake import check_excel
    from release_smoke import create_host

    if os.getenv("P5_SDK"):
        release_smoke.SDK = Path(os.environ["P5_SDK"]).resolve()
    from report_samples import generator

    (d,) = [
        row
        for row in release["decisions"]
        if row["kind"] in ("acceptance", "release")
        and row["status"] == "waiting_confirmation"
        and row["output"] == output
    ]
    digest = d["data"]["archive_sha256"]
    view = client.call(
        "query.domain.workflow",
        project_id=case["scope"]["project_id"],
        epoch=case["scope"]["domain_epoch"],
        execution_id=case["root"],
    )
    assert view["runtime"]["root_instance_id"] == d["instance_id"] == case["root"]
    candidate = bound_candidate(release, digest, view)
    assert (
        release["holdout"]["state"] == "passed"
        and release["holdout"]["archive_sha256"] == digest
    )
    assert candidate["signature"] == "trusted"
    raw = client.post(
        "/materials/content", {**case["scope"], "reference": candidate["archive"]}
    )
    assert hashlib.sha256(raw).hexdigest() == digest
    body = base64.b64encode(raw).decode()
    preflight = d["kind"] == "release"
    destination = out / (("pre-h3-" if preflight else "pre-h2-") + output)
    destination.mkdir(mode=0o700, exist_ok=True)
    with (
        tempfile.TemporaryDirectory(prefix="candidate-review-") as temp,
        create_host(
            Path(temp),
            Path(os.environ.get("P5_HOST", ROOT / "target/debug/devdesk-host")),
            Path(os.environ.get("P5_WEB", ROOT / "web/dist/core")),
        ) as (host, token),
    ):
        host.call(
            "domain.trust.add",
            key_id="construction-daily-key",
            publisher="construction-daily",
            public_key=(out / "publisher.ed25519.pub").read_text().strip(),
        )
        proof = host.call("domain.review", archive=body)
        assert proof["signature"]["status"] == "trusted"
        install = host.call(
            "domain.install",
            archive=body,
            approved_review_digest=proof["review_digest"],
        )
        assert install["digest"] == digest
        epoch = host.call(
            "domain.activate",
            digest=digest,
            epoch=host.call("query.domain.active")["epoch"],
        )["epoch"]
        evidence = {
            "archive": digest, "build": candidate["build_id"], "output": output, "cases": []
        }
        for kind, example in examples(
            full=preflight, scoped_subtotals=not case["data"]["destination"]
        ):
            if preflight and kind != "over-peak":
                continue
            generator.create_case(destination, kind, example)
            folder = destination / kind
            project = host.call(
                "domain.project.create",
                epoch=epoch,
                title="Isolated " + kind,
                command_id=uuid4().hex,
            )["id"]
            scope = {"project_id": project, "domain_epoch": epoch}
            current = host.call("query.workspace", **scope)["active_project"]
            defaults = candidate["manifest"]["defaults"]
            host.call(
                "project.configuration.update",
                **scope,
                target=project,
                command_id=uuid4().hex,
                expected_revision=current["revision"],
                payload={
                    k: defaults[k]
                    for k in ("standard_ref", "workflow_ref", "orchestration")
                }
                | {"role_agent_bindings": defaults.get("role_agent_bindings", {})},
            )
            subprocess.run(
                [
                    "node",
                    ROOT / "tests/entrypoints/report_browser.mjs",
                    host.origin,
                    project,
                    folder,
                    example[0],
                    "repeat",
                    "hints"
                    if case["data"]["destination"]
                    and "settlement"
                    not in json.loads(case["data"]["previous"])["compute"]
                    else "preacceptance",
                ],
                check=True,
                timeout=240,
                env={**os.environ, "DEVDESK_VERIFY_ACCESS_TOKEN": token},
            )
            receipt = json.loads((folder / "receipt.json").read_text())
            assert len(receipt["starts"]) == 1
            check_excel(
                (folder / "rendered.xlsx").read_bytes(),
                receipt["reference"]["sha256"],
                folder,
            )
            evidence["cases"].append(
                {"case": kind, "totals": example[4], "receipt": receipt}
            )
            print("Verified candidate", kind, receipt["reference"]["sha256"])
        if not preflight and not case["data"]["destination"]:
            project = host.call(
                "domain.project.create",
                epoch=epoch,
                title="Bad batches",
                command_id=uuid4().hex,
            )["id"]
            scope = {"project_id": project, "domain_epoch": epoch}
            current = host.call("query.workspace", **scope)["active_project"]
            host.call(
                "project.configuration.update",
                **scope,
                target=project,
                command_id=uuid4().hex,
                expected_revision=current["revision"],
                payload={
                    k: defaults[k]
                    for k in ("standard_ref", "workflow_ref", "orchestration")
                }
                | {"role_agent_bindings": defaults.get("role_agent_bindings", {})},
            )
            evidence["rejections"] = inspect_rejections(
                host, token, scope, epoch, destination
            )
        if not preflight and verify_batches is not None:
            evidence["batch_cases"] = verify_batches(
                host, token, epoch, destination, candidate, other_project=project
            )
        write(destination / "verified.json", evidence)


def inspect_rejections(host, token, scope, epoch, destination):
    """Replay hidden bad batches on the installed candidate, with no accepted download."""
    from shutil import copyfile

    def workbooks():
        rows = host.call(
            "query.domain.entities",
            project_id=scope["project_id"],
            epoch=epoch,
            types=["construction-daily.workbook:1"],
        )["records"]
        return {r["id"]: r["data"]["sha256"] for r in rows}

    before = workbooks()
    assert not before
    records = {}
    revisions = {}
    for key, reason in (("formula", "公式"), ("combined", "单位"), ("zero", "分母")):
        source = ROOT / "target/domain-onboarding/samples/exceptions" / key
        sample = json.loads((source / "expected.json").read_text())
        day = sample["day"]
        revisions[day] = revisions.get(day, 0) + 1
        folder = destination / key
        folder.mkdir(exist_ok=True)
        assert {row["name"] for row in sample["inputs"]} == {"工程量.xlsx", "人工.xlsx"}
        for row in sample["inputs"]:
            path = source / row["name"]
            assert hashlib.sha256(path.read_bytes()).hexdigest() == row["sha256"]
            copyfile(path, folder / row["name"])
        copyfile(source / "expected.json", folder / "expected.json")
        subprocess.run(
            [
                "node",
                ROOT / "tests/entrypoints/report_browser.mjs",
                host.origin,
                scope["project_id"],
                folder,
                day,
                "invalid",
                reason,
                str(revisions[day]),
            ],
            check=True,
            timeout=180,
            env={**os.environ, "DEVDESK_VERIFY_ACCESS_TOKEN": token},
        )
        evidence = json.loads((folder / "rejection.json").read_text())
        assert len(evidence["starts"]) == 1 and reason in evidence["reason"]
        assert workbooks() == before
        records[key] = evidence
    return records
