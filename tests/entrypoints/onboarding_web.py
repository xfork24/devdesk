"""Sign three synthetic outputs in the actual onboarding iframe and verify the first download.

The ephemeral source package uses the production contribution, web code, RPC
declarations, material transport and managed release services. Its three
authors are deterministic test workers, never an external Agent or operator.
A fresh data directory, keys and generated samples are mandatory.
"""

import argparse
import json
import os
import subprocess
import tempfile
from pathlib import Path
from uuid import uuid4
from zipfile import ZipFile

import release_smoke as probe
from openpyxl import load_workbook
from release_smoke import ROOT, Reports, digest, generator
from report_materials import material
from verify import compare_expected

DOMAIN = "domain-onboarding"
WEB = ROOT / "tests" / "browser" / "domain-onboarding" / "signatures.mjs"


def source():
    spec = probe.model()
    spec["domain"]["id"] = DOMAIN
    spec["domain"]["name"] = "Synthetic onboarding signatures"
    spec["entities"]["matter"] = spec["entities"].pop("case")
    # The production history page reads current and legacy items together.
    for name in ("application", "onboarding", "expansion", "handoff"):
        spec["entities"][name] = {
            "name": name.title(),
            "fields": {"title": "string", "request": "string", "materials": "array"},
        }
    spec["entities"]["tracking"] = {
        "name": "Tracking",
        "fields": {"matter": "string", "execution": "string"},
    }
    fields = {
        name: "string"
        for name in ["title", "request", "day", "destination", "previous"]
    }
    fields.update(materials="array", references="array")
    spec["entities"]["matter"]["fields"] = fields
    spec["deliveries"]["brief"]["fields"] = fields
    batch = Reports()
    batch.setUp()
    spec["workflows"]["exercise"]["steps"][0]["arguments"]["plan"] = {
        "literal": batch.plan
    }
    return spec


def prepare_ui(package):
    # Last UI with the legacy report signing flow, built from fa02dc44.
    # Current onboarding only launches service requests.
    with ZipFile(ROOT / "tests/fixtures/domain-packages/domain-onboarding-legacy-ui.zip") as archive:
        production = json.loads(archive.read("manifest.json"))
        schema = json.loads(archive.read("configurations/entity-types/model.json"))
        for member in archive.namelist():
            if member.startswith("ui/") and not member.startswith("ui/web/devdesk-"):
                archive.extract(member, package)
    path = package / "domain.json"
    manifest = json.loads(path.read_text())
    manifest["ui"] = production["ui"]
    # Rebuild the SDK workbench wrapper around the frozen page.
    manifest["ui"]["targets"][0]["bindings"][0].update(
        entry="ui/web/workbench.mjs", export="Onboarding"
    )
    manifest["workbench"] = json.loads(
        (ROOT / "plugins/domain-onboarding/domain.json").read_text()
    )["workbench"]
    # Keep the production workbench bindings. Only the isolated synthetic
    # workflow runs here, so do not publish an asynchronous intake handler.
    manifest["services"] = [
        {
            **{key: service[key] for key in ("id", "version", "title")},
            "operations": {
                key: operation
                for key, operation in service["operations"].items()
                if "effect" not in operation
            },
        }
        for service in production["services"]
        if any("effect" not in op for op in service["operations"].values())
    ]
    manifest["requires"]["rpc"] = sorted(
        set(production["requires"]["rpc"] + manifest["requires"].get("rpc", []))
    )
    path.write_text(json.dumps(manifest))
    # Keep the fixture's legacy signing model and the package's published read
    # models. Factory history may be pruned without changing the current UI.
    models = package / "configurations/entity-types/model.json"
    catalog = json.loads(models.read_text())
    for current, definition in schema.items():
        if current.rsplit(":", 1)[0] == DOMAIN + ".onboarding":
            catalog[current] = {k: v for k, v in definition.items() if k != "workflows"}
    models.write_text(json.dumps(catalog))
    worker = package / "runtime" / "worker.mjs"
    worker.write_text(worker.read_text().replace(probe.DOMAIN + ".", DOMAIN + "."))


def run(binary, web, interrupt, withdraw=False):
    destination = ROOT / "target/domain-onboarding/upgrade-live"
    destination.mkdir(exist_ok=True, parents=True)
    out = Path(tempfile.mkdtemp(prefix="signatures-", dir=destination))
    print("Evidence", out, flush=True)
    for name in ["public", "holdout", "pilot"]:
        generator.create_case(out, name, generator.CASES[name])
    generator.create_case(
        out, "corrected", (generator.CASES["pilot"][0], *generator.CASES["holdout"][1:])
    )
    with tempfile.TemporaryDirectory(prefix="isolated-", dir=out) as tmp:
        folder = Path(tmp)
        archive = probe.compile_fixture(
            folder, True, source_model=source(), prepare_ui=prepare_ui
        )
        with probe.create_host(folder, binary, web) as (client, token):
            scope = probe.exercise(client, folder, archive, configure_only=True)

            def screen(stage, project=None):
                # A unique scope is generated inside this process, with no path
                # accepting requests for an existing user's account or dataset.
                subprocess.run(
                    [
                        "node",
                        WEB,
                        client.origin,
                        project or scope["project_id"],
                        out,
                        stage,
                    ],
                    env={
                        "PATH": os.environ["PATH"],
                        "HOME": str(Path.home()),
                        "DEVDESK_VERIFY_ACCESS_TOKEN": token,
                        "DEVDESK_TEST_RUN": uuid4().hex,
                    },
                    check=True,
                    timeout=350,
                )

            screen("withdraw" if withdraw else "approve")
            records = client.call(
                "query.domain.entities",
                project_id=scope["project_id"],
                epoch=scope["domain_epoch"],
                types=[DOMAIN + ".tracking:1"],
            )["records"]
            assert len(records) == 1, records
            root = records[0]["data"]["execution"]
            if withdraw:
                recovered = json.loads((out / "recovered-launch.json").read_text())
                assert recovered["committed"] == root
                assert recovered["launches"] == [
                    "intake-" + records[0]["data"]["matter"]
                ]
                print("PASS recovered lost launch after reload, one execution and link")
                result = client.call("query.workflow_release", **scope, root=root)
                assert not result["items"]
                h1 = next(d for d in result["decisions"] if d["kind"] == "requirements")
                assert h1["withdrawn"] and not h1["signed"] and not h1["withdrawable"]
                command = json.loads((out / "withdraw-command.json").read_text())
                for k in ["root", "output", "confirmation_id", "reason", "command_id"]:
                    assert h1["withdrawal"][k] == command[k]
                (out / "evidence.json").write_text(
                    json.dumps(h1["withdrawal"], ensure_ascii=False, indent=2)
                )
                print(
                    "PASS signed H1 withdrawn from web, exact receipt and history preserved"
                )
                return
            job = probe.wait_job(client, scope, root, "awaiting_first")
            result = client.call("query.workflow_release", **scope, root=root)
            assert len(result["decisions"]) == 3 and all(
                d["signed"] for d in result["decisions"]
            )
            assert result["holdout"]["state"] == "passed"
            assert result["holdout"]["archive_sha256"] == job["installed_digest"]
            for name in ["public", "holdout"]:
                actual = (out / name / "rendered.xlsx").read_bytes()
                expected = (out / name / "预期日报.xlsx").read_bytes()
                assert compare_expected(material("expected.xlsx", expected), actual)[
                    "verified"
                ]
                source_ref = (
                    result["holdout"]["sample"]
                    if name == "holdout"
                    else job["candidate"]["sample"]
                )
                assert digest(actual) == source_ref["sha256"]
            pilot = out / "pilot"

            def submit_pilot(mode):
                subprocess.run(
                    [
                        "node",
                        ROOT / "tests/entrypoints/report_browser.mjs",
                        client.origin,
                        job["project"],
                        pilot,
                        generator.CASES["pilot"][0],
                        mode,
                    ],
                    env={**os.environ, "DEVDESK_VERIFY_ACCESS_TOKEN": token},
                    check=True,
                    timeout=150,
                )

            def outputs():
                # List projections include mutable workflow progress. Compare
                # the full persisted workbook records across restart instead.
                rows = client.call(
                    "query.domain.entities",
                    project_id=job["project"],
                    epoch=job["epoch"],
                    types=[probe.APP + ".workbook:1"],
                )["records"]
                return [
                    client.call(
                        "query.domain.entity",
                        project_id=job["project"],
                        epoch=job["epoch"],
                        entity_id=row["id"],
                    )
                    for row in rows
                ]

            submit_pilot("interrupt" if interrupt else "upgrade")
            if interrupt:
                originals = outputs()
                assert len(originals) == 1
                assert (
                    digest((pilot / "without-receipt.xlsx").read_bytes())
                    == originals[0]["data"]["sha256"]
                )
                assert probe.wait_job(client, scope, root, "awaiting_first") == job

        with probe.create_host(folder, binary, web) as (client, token):
            if interrupt:
                assert probe.wait_job(client, scope, root, "awaiting_first") == job
                assert outputs() == originals
                submit_pilot("recover")
                assert outputs() == originals
                assert (pilot / "rendered.xlsx").read_bytes() == (
                    pilot / "without-receipt.xlsx"
                ).read_bytes()
            receipt = probe.wait_job(client, scope, root, "handed_over")
            assert receipt["first"]["sha256"] == digest(
                (pilot / "rendered.xlsx").read_bytes()
            )
            assert list(load_workbook(pilot / "rendered.xlsx")["日报"].values) == list(
                load_workbook(pilot / "预期日报.xlsx")["日报"].values
            )
            first = receipt["first"]
            assert first["transfer_id"] and first["verified_at"] >= first["received_at"]
            assert first["workflow_ref"] == job["configuration"]["workflow_ref"]
            assert first["standard_ref"] == job["configuration"]["standard_ref"]
            assert first["project_configuration_id"] == job["adopted"]["id"]
            assert first["batch"] and first["work_configuration_ref"]
            assert first["entity"] == outputs()[0]["id"]
            assert (
                sum(event["to"] == "handed_over" for event in receipt["history"]) == 1
            )
            screen("verify")
            screen("correction", job["project"])
            revised = outputs()
            assert len(revised) == 2
            second = next(item for item in revised if item["id"] != first["entity"])
            content = (out / "corrected" / "rendered.xlsx").read_bytes()
            assert digest(content) == second["data"]["sha256"] != first["sha256"]
            assert compare_expected(
                material(
                    "expected.xlsx", (out / "corrected" / "预期日报.xlsx").read_bytes()
                ),
                content,
            )["verified"]
            records = client.call(
                "query.domain.entities",
                project_id=scope["project_id"],
                epoch=scope["domain_epoch"],
                types=[DOMAIN + ".matter:1", DOMAIN + ".tracking:1"],
            )["records"]
            assert len(records) == 3
            draft = next(item for item in records if item["data"].get("previous"))
            assert not draft["data"]["materials"] and not draft["data"]["references"]
            previous = json.loads(draft["data"]["previous"])
            assert (
                previous["root"] == root and previous["release_id"] == job["release_id"]
            )
            assert (
                previous["workbook"] == second["id"] and previous["category"] == "rule"
            )
            assert previous["sha256"] == digest(content)
            method = "workflow.release.feedback"
            command = json.loads((out / "feedback-command.json").read_text())
            assert command["workbook_id"] == second["id"]
            replay = client.call(method, **command)
            assert replay["matter"] == draft["id"] and replay["state"] == "draft"
            assert replay["source_project"] == scope["project_id"]
            for change, explanation in [
                ({"description": "另一个问题"}, "其他操作"),
                ({"sha256": first["sha256"], "command_id": str(uuid4())}, "摘要一致"),
                (
                    {"category": "method", "command_id": str(uuid4())},
                    "没有可联系的分析师",
                ),
            ]:
                try:
                    client.call(method, **(command | change))
                except probe.Invalid as error:
                    assert explanation in str(error), error
                else:
                    raise AssertionError("Feedback should have failed: " + explanation)
            screen("revision")
            records = client.call(
                "query.domain.entities",
                project_id=scope["project_id"],
                epoch=scope["domain_epoch"],
                types=[DOMAIN + ".matter:1", DOMAIN + ".tracking:1"],
            )["records"]
            assert len(records) == 4
            resumed = next(item for item in records if item["id"] == draft["id"])
            assert resumed["data"]["previous"] == draft["data"]["previous"]
            assert len(resumed["data"]["materials"]) == 2
            assert "请核对跨日班组。" in resumed["data"]["request"]
            next_root = next(
                item["data"]["execution"]
                for item in records
                if item["data"].get("matter") == draft["id"]
            )
            assert next_root != root
            pending = client.call("query.workflow_release", **scope, root=next_root)
            assert not any(d["signed"] for d in pending["decisions"])
            defect = client.call(
                method,
                **(
                    command
                    | {
                        "category": "defect",
                        "command_id": str(uuid4()),
                        "description": "校验提示未显示准确的单元格。合成样本联调。",
                    }
                ),
            )
            assert defect["matter"] != draft["id"] and defect["state"] == "draft"
            bug = client.call(
                "query.domain.entity",
                project_id=scope["project_id"],
                epoch=scope["domain_epoch"],
                entity_id=defect["matter"],
            )
            assert "工具缺陷" in bug["data"]["title"]
            assert json.loads(bug["data"]["previous"])["category"] == "defect"
            assert probe.wait_job(client, scope, root, "handed_over") == receipt
            proof = {
                "fixture": "synthetic controlled authors",
                "root": root,
                "project": scope["project_id"],
                "approvals": job["approvals"],
                "installed_digest": job["installed_digest"],
                "holdout": result["holdout"],
                "first": receipt["first"],
                "state": receipt["state"],
                "interrupted": interrupt,
                "corrected": second["id"],
                "defect_draft": defect["matter"],
                "feedback": {
                    "matter": draft["id"],
                    "previous": previous,
                    "next_root": next_root,
                },
            }
            (out / "evidence.json").write_text(
                json.dumps(proof, ensure_ascii=False, indent=2)
            )
            print(
                "PASS three signatures, two trial downloads, first receipt, correction, linked revision and defect draft",
                flush=True,
            )


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--host", type=Path, required=True)
    parser.add_argument("--web", type=Path, required=True)
    modes = parser.add_mutually_exclusive_group()
    modes.add_argument("--interrupt", action="store_true")
    modes.add_argument("--withdraw", action="store_true")
    args = parser.parse_args()
    run(args.host.resolve(), args.web.resolve(), args.interrupt, args.withdraw)
