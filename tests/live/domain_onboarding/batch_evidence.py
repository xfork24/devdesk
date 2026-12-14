"""Reproduce blocked acceptance cases against the immutable delivered archive."""

import base64
import hashlib
import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path
from uuid import uuid4

from intake import ROOT, check_excel, write
from openpyxl import load_workbook
from release_smoke import create_host
from report_samples import generator


def samples(out):
    for case in [
        "missing",
        "formula",
        "negative",
        "date",
        "unit",
        "hidden",
        "empty",
        "unpaired",
        "zero",
        "correct",
        "revised",
    ]:
        example = generator.CASES["holdout"]
        if case == "revised":
            example = (example[0], *generator.CASES["pilot"][1:])
        generator.create_case(out, case, example)
        if case in ("correct", "revised"):
            continue
        file = out / case / ("人工.xlsx" if case == "zero" else "工程量.xlsx")
        workbook = load_workbook(file)
        sheet = workbook.active
        if case == "hidden":
            sheet.row_dimensions[2].hidden = True
        elif case == "empty":
            sheet.delete_rows(2, sheet.max_row - 1)
        elif case == "zero":
            for cell in sheet["C"][1:]:
                cell.value = 0
        else:
            key, value = {
                "missing": ("C2", None),
                "formula": ("C2", "=2+3"),
                "negative": ("C2", -5),
                "date": ("D2", "2026-01-02"),
                "unit": ("E2", "cm3"),
                "unpaired": ("B2", "Z"),
            }[case]
            sheet[key] = value
        workbook.save(file)
        (file.parent / "expected.json").unlink(missing_ok=True)


def main(out):
    archive = (out.parent / "delivered.zip").read_bytes()
    [build] = json.loads((out / "after-build.json").read_text())["builds"]
    cand = build["value"]
    digest = hashlib.sha256(archive).hexdigest()
    handoff = cand["manifest"]["handoff"]
    assert digest == cand["archive"]["sha256"] == handoff["archive_sha256"]
    assert len(archive) == cand["archive"]["size"] == handoff["archive"]["size"]
    directory = Path(tempfile.mkdtemp(prefix="batch-check-", dir=out))
    print(directory, flush=True)
    samples(directory)
    with (
        tempfile.TemporaryDirectory(prefix="batch-host-") as temp,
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
        body = base64.b64encode(archive).decode()
        proof = host.call("domain.review", archive=body)
        assert (
            proof["signature"]["status"] == "trusted"
            and proof["review_digest"] == cand["review_digest"]
        )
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
        project = host.call(
            "domain.project.create",
            epoch=epoch,
            title="批次补证",
            command_id=uuid4().hex,
        )["id"]
        scope = {"project_id": project, "domain_epoch": epoch}
        current = host.call("query.workspace", **scope)["active_project"]
        defaults = cand["manifest"]["defaults"]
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
                Path(__file__).with_suffix(".mjs"),
                host.origin,
                project,
                directory,
                generator.CASES["holdout"][0],
            ],
            check=True,
            timeout=500,
            env={**os.environ, "DEVDESK_VERIFY_ACCESS_TOKEN": token},
        )
        evidence = json.loads((directory / "browser.json").read_text())
        evidence.update(
            archive=digest, bytes=len(archive), review_digest=proof["review_digest"]
        )
        rows = evidence["results"]
        assert len(rows) == len({row["root"] for row in rows}) == 11
        for i, row in enumerate(rows):
            view = host.call(
                "query.domain.workflow",
                project_id=project,
                epoch=epoch,
                execution_id=row["root"],
            )["runtime"]
            assert view["status"] == row["status"]
            assert view["owner_id"] == row["owner"]
            versions = host.call(
                "query.work_configuration", **scope, owner_id=row["owner"]
            )["history"]
            runs = {v["data"]["instance_id"] for v in versions}
            assert runs == {row["root"]}, runs
            row["instances"] = len(runs)
            row["start_requests"] = evidence["starts"].count(
                "report-run-" + row["owner"]
            )
            assert row["start_requests"] in (1, 2)
            assert view["steps"][-1]["id"] == row["step"]
            row["input_sha256"] = [
                hashlib.sha256(
                    (directory / row["name"] / f"{label}.xlsx").read_bytes()
                ).hexdigest()
                for label in ("工程量", "人工")
            ]
            for source in row["input_sha256"]:
                assert source in json.dumps(view["inputs"])
            if i < 9:
                assert any(
                    s["reason"] == row["message"] and not s["outputs"]
                    for s in view["steps"]
                )
        [first] = rows[9]["hashes"]
        [second] = set(rows[10]["hashes"]) - {first}
        assert first in rows[10]["hashes"]
        for case, sha, expected in [
            ("correct", first, "correct"),
            ("revised", first, "correct"),
            ("revised", second, "revised"),
        ]:
            file = directory / case / (sha + ".xlsx")
            check_excel(file.read_bytes(), sha, directory / expected)
            ws = load_workbook(file)["日报"]
            values = list(ws.values)[2:]
            assert values == sorted(values, key=lambda r: r[:2])
            assert all(c.data_type == "n" for row in list(ws.rows)[2:] for c in row[2:])
            assert all(row[4].number_format == "0.00" for row in list(ws.rows)[2:])
            rows[9 if expected == "correct" else 10]["verified_rows"] = values
        write(directory / "verified.json", evidence)
        print("Verified original and revised workbooks", first, second)


if __name__ == "__main__":
    main(Path(sys.argv[1]).resolve())
