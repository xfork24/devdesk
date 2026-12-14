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


def examples(full=False):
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


def run(out, client, case, release, output):
    from intake import check_excel
    from release_smoke import create_host
    from report_samples import generator

    (d,) = [
        row
        for row in release["decisions"]
        if row["kind"] in ("acceptance", "release")
        and row["status"] == "waiting_confirmation"
        and row["output"] == output
    ]
    digest = d["data"]["archive_sha256"]
    (candidate,) = [
        r["value"]
        for r in release["builds"]
        if r["value"]["archive"]["sha256"] == digest
    ]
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
            Path(temp), ROOT / "target/debug/devdesk-host", ROOT / "web/dist/core"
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
        evidence = {"archive": digest, "output": output, "cases": []}
        for kind, example in examples(full=preflight):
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
                    "hints" if case["data"]["destination"] else "preacceptance",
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
        write(destination / "verified.json", evidence)
