"""Read a real fixed Standard substitution before regenerating a domain model."""

import argparse
import json
from pathlib import Path
from uuid import uuid4

from rsi_rebuild import ROOT, Client, activate, build, install, run_cli, start, stop


def test(host, out, sdk):
    out.mkdir(mode=0o700, parents=True)
    model = json.loads(
        (ROOT / "tests/fixtures/domain-models/editorial.json").read_text()
    )
    model["entry"] = {"mode": "rust", "workflow": "approve"}
    columns = {"original": "string", "incoming": "string"}
    model["entities"]["manuscript"]["fields"].update(columns)
    model["deliveries"]["submitted-manuscript"]["fields"].update(columns)
    path = out / "model.json"
    path.write_text(json.dumps(model))
    source, archive = build(sdk, path, out, "source")
    child, url = start(host, out / "data", None, out)
    try:
        c = Client(url)
        epoch = activate(c, install(c, archive))
        project = c.call(
            "domain.project.create",
            epoch=epoch,
            title="Workflow substitution",
            command_id=uuid4().hex,
        )["id"]

        def query(kind, **params):
            return c.call(kind, project_id=project, domain_epoch=epoch, **params)

        def command(kind, payload, target=None, revision=None):
            return query(
                kind,
                command_id=uuid4().hex,
                target=target,
                expected_revision=revision,
                payload=payload,
            )

        defaults = json.loads((source / "catalog/defaults.json").read_text())
        original = defaults["workflow_ref"]
        document = query("query.configuration_records", refs=[original])["records"][0][
            "data"
        ]
        document["steps"][0]["executor"]["arguments"]["title"]["source"]["pointer"] = (
            "/original"
        )
        draft = command(
            "workflow.create",
            {
                "name": "Use original title",
                "scope": "project:" + project,
                "document": document,
            },
        )
        flow = command("workflow.publish", {}, draft["id"], draft["revision"])["id"]
        overrides = [{"source_ref": original, "replacement_ref": flow}]
        config = command(
            "project.configuration.update",
            {
                "standard_ref": defaults["standard_ref"],
                "standard_overrides": overrides,
                "orchestration": {"mode": "rust"},
                "role_agent_bindings": {},
            },
            project,
            query("query.workspace")["active_project"]["revision"],
        )

        def recompile(name, conflict):
            model["domain"].update(version="1.0.1", revision=2)
            model["deliveries"]["review-receipt"]["name"] = "Updated receipt"
            if conflict:
                model["workflows"]["approve"]["steps"][0]["arguments"]["title"][
                    "pointer"
                ] = "/incoming"
            next_path = out / (name + ".json")
            next_path.write_text(json.dumps(model))
            message = run_cli(
                sdk,
                "compile-model",
                next_path,
                "--base-model",
                path,
                "--url",
                url,
                "--project",
                project,
                "--out",
                out / name,
                cwd=out,
                reject=conflict,
            )
            if conflict:
                assert (
                    "/workflows/approve/steps/review/arguments/title/pointer" in message
                    and "双方修改" in message
                ), message

        recompile("updated", False)
        updated = json.loads((out / "updated/.model.json").read_text())
        assert (
            updated["workflows"]["approve"]["steps"][0]["arguments"]["title"]["pointer"]
            == "/original"
        )
        assert updated["workflows"]["approve"]["steps"][0]["approval"] == "human"
        proof = json.loads((out / "updated/.model-merge.json").read_text())[
            "selection"
        ]["workflow"]
        assert proof["overrides"] == overrides and proof["snapshot_digest"]
        recompile("conflict", True)
        assert (
            query("query.project_configuration")["configuration"]["id"] == config["id"]
        )
        (out / "verified.json").write_text(
            json.dumps(
                {
                    "selection_id": config["id"],
                    "preserved_reference": True,
                    "human_approval_preserved": True,
                    "conflict_rejected": True,
                    **proof,
                },
                indent=2,
            )
        )
        print("Verified Standard closure and workflow field retention")
    finally:
        stop(child)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--host", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--sdk", type=Path, default=ROOT / "sdk/domain")
    args = parser.parse_args()
    test(args.host.resolve(), args.output.resolve(), args.sdk.resolve())
