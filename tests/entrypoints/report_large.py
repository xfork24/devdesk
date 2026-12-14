"""Isolated SDK trial and real iframe verification over the entity inline limit."""

import base64
import io
import json
import os
import subprocess
import tempfile
from pathlib import Path
from uuid import uuid4

from openpyxl import load_workbook
from release_smoke import ROOT, create_host, digest, generator
from report_materials import material
from verify import compare_expected, verify


def check_large(trial, host, web, folder, archive, build, plan):
    target = ROOT / "target/domain-onboarding/upgrade-live"
    target.mkdir(parents=True, exist_ok=True)
    output = Path(tempfile.mkdtemp(prefix="large-", dir=target))
    print("Evidence", output, flush=True)
    day = "2026-12-24"
    limit = 16 * 1024
    size = 1800
    groups = [f"标段{i:05d}" for i in range(1, size + 1)]
    left = output / "工程量.xlsx"
    right = output / "人工.xlsx"
    answer = output / "预期日报.xlsx"
    generator.workbook(
        left,
        "工程量",
        [generator.QUANTITY]
        + [[key, "B", i * 3, day, "m3"] for i, key in enumerate(groups, 1)],
    )
    generator.workbook(
        right,
        "人工",
        [generator.HOURS] + [[key, "B", i * 2, day] for i, key in enumerate(groups, 1)],
    )
    generator.workbook(
        answer,
        "日报",
        [[day], generator.COLUMNS]
        + [[key, "B", i * 3, i * 2, 1.5] for i, key in enumerate(groups, 1)],
        header=2,
    )
    assert min(file.stat().st_size for file in (left, right, answer)) > limit
    files = [material(f.name, f.read_bytes()) for f in (left, right)]
    doc = load_workbook(answer)
    position = f"E{size + 2}"
    doc.active[position] = 8765432
    negative = io.BytesIO()
    doc.save(negative)
    error = trial(
        materials=files, day=day, expected=material("private.xlsx", negative.getvalue())
    )
    assert error["ok"] is False and error["error"]["code"] == "holdout_difference", (
        error.get("error")
    )
    assert error["error"][
        "location"
    ] == "工作表 1!" + position and "8765432" not in str(error)
    print("PASS isolated trial located a last-row discrepancy", position, flush=True)
    # A separate empty installation has only this package. Submit via the
    # packaged page without manually binding the item or invoking workflow.start.
    with create_host(folder, host, web) as (client, token):
        blob = base64.b64encode(archive.read_bytes()).decode()
        review = client.call("domain.review", archive=blob)
        package = client.call(
            "domain.install",
            archive=blob,
            approved_review_digest=review["review_digest"],
        )
        assert package["digest"] == build["archive_sha256"]
        epoch = client.call("query.domain.active")["epoch"]
        activated = client.call(
            "domain.activate", digest=package["digest"], epoch=epoch
        )
        epoch = activated["epoch"]
        project = client.call(
            "domain.project.create",
            epoch=epoch,
            title="Large synthetic order",
            command_id=uuid4().hex,
        )["id"]
        scope = {"project_id": project, "domain_epoch": epoch}
        prior = client.call("query.workspace", **scope)["active_project"]
        defaults = {"role_agent_bindings": {}, **activated["defaults"]}
        client.call(
            "project.configuration.update",
            **scope,
            target=project,
            expected_revision=prior["revision"],
            command_id=uuid4().hex,
            payload={
                k: defaults[k]
                for k in (
                    "standard_ref",
                    "workflow_ref",
                    "role_agent_bindings",
                    "orchestration",
                )
            },
        )
        subprocess.run(
            [
                "node",
                Path(__file__).with_name("report_browser.mjs").resolve(),
                client.origin,
                project,
                output,
                day,
                "large",
                "receipt",
            ],
            check=True,
            timeout=145,
            env={**os.environ, "DEVDESK_VERIFY_ACCESS_TOKEN": token},
        )
        receipt = json.loads((output / "receipt.json").read_text())
        assert len(receipt["starts"]) == 1 and receipt["project_id"] == project
        raw = (output / "rendered.xlsx").read_bytes()
        assert digest(raw) == receipt["reference"]["sha256"] and len(raw) > limit
        comparison = compare_expected(material(answer.name, answer.read_bytes()), raw)
        assert comparison["verified"] and comparison["checked_cells"] == 6 + size * 5
        audit = verify(
            {
                "plan": plan,
                "day": day,
                "materials": files,
                "output": material("rendered.xlsx", raw),
            }
        )
        assert audit["verified"] and audit["row_count"] == size
        records = client.call(
            "query.domain.entities",
            project_id=project,
            epoch=epoch,
            types=["construction-daily.workbook:1"],
        )["records"]
        assert len(records) == 1
        record = records[0]
        data = record["data"]
        inline = len(
            json.dumps(data, separators=(",", ":"), ensure_ascii=False).encode()
        )
        assert data["partial"] and data["row_count"] == size and inline <= limit
        assert (
            data["output"] == receipt["reference"]
            and data["plan_digest"] == build["plan_digest"]
        )
        run = client.call(
            "query.domain.workflow",
            project_id=project,
            epoch=epoch,
            execution_id=record["origin"]["root_id"],
        )["record"]["data"]
        assert (
            run["status"] == "completed"
            and run["plan"]["standard_ref"] == defaults["standard_ref"]
            and run["workflow_ref"] == defaults["workflow_ref"]
        )
        owner = client.call(
            "query.domain.entity",
            project_id=project,
            epoch=epoch,
            entity_id=record["origin"]["owner_id"],
        )
        assert [file["sha256"] for file in owner["data"]["materials"]] == audit[
            "inputs"
        ]
        result = {
            "inline_bytes": inline,
            "archive_sha256": build["archive_sha256"],
            "standard_ref": run["plan"]["standard_ref"],
            "workflow_ref": run["workflow_ref"],
            "source_bytes": [f.stat().st_size for f in (left, right)],
            "report_bytes": len(raw),
            "comparison": comparison,
            "audit": audit,
            "receipt": receipt,
            "origin": record["origin"],
            "entity": record["id"],
            "mismatch": error["error"],
        }
        generator.put(output / "evidence.json", result)
        print(
            "PASS isolated iframe",
            size,
            "rows,",
            len(raw),
            "bytes, entity",
            inline,
            "bytes,",
            comparison["checked_cells"],
            "cells",
            flush=True,
        )
