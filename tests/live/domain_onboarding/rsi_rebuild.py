"""Verify local method retention during goal-team regeneration with a synthetic local Skill."""

import argparse
import hashlib
import json
import sys
from pathlib import Path
from uuid import uuid4
from zipfile import ZipFile

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "tests/entrypoints"))
from domain_model_contract import Client, activate, build, install, run_cli, start, stop


def test(host, out, sdk):
    out.mkdir(mode=0o700, parents=True)
    model = ROOT / "tests/fixtures/domain-models/production.json"
    original, archive = build(sdk, model, out, "source")
    child, url = start(host, out / "data", None, out)
    try:
        c = Client(url)
        epoch = activate(c, install(c, archive))
        project = c.call(
            "domain.project.create",
            epoch=epoch,
            title="Project-local methods",
            command_id=uuid4().hex,
        )["id"]

        def select(directory, *other):
            args = [
                "select-model",
                directory,
                "--url",
                url,
                "--project",
                project,
                *other,
            ]
            preview = json.loads(run_cli(sdk, *args, cwd=out))
            plan = preview["preview"]
            rollback = "--rollback" in other
            version = archive if directory == original else candidate
            assert plan["action"] == ("rollback" if rollback else "adopt")
            assert plan["project_id"] == project and plan["epoch"] == epoch
            assert (
                plan["package_digest"]
                == hashlib.sha256(version.read_bytes()).hexdigest()
            )
            expected = (
                binding["data"]
                if rollback
                else json.loads((directory / "catalog/defaults.json").read_text())
            )
            for field in ("role_agent_bindings", "orchestrator_role_ref"):
                assert plan[field] == expected[field]
            assert not plan["role_runtime_bindings"]
            if directory != original and not rollback:
                [method] = plan["project_methods"]
                assert method["role"] == "production.role.editor:2"
                assert method["skills"] == ["production.skill.proof:2", private]
                assert plan["selection_id"] == binding["id"]
            else:
                assert not plan.get("project_methods")
            (out / (directory.name + "-" + plan["action"] + ".json")).write_text(
                json.dumps(preview, indent=2)
            )
            run_cli(sdk, *args, "--approve", "stale", cwd=out, reject=True)
            applied = json.loads(
                run_cli(sdk, *args, "--approve", preview["preview_digest"], cwd=out)
            )
            assert applied["preview"] == plan
            assert applied["preview_digest"] == preview["preview_digest"]
            return applied

        def query(kind, **params):
            return c.call(kind, project_id=project, domain_epoch=epoch, **params)

        def read(ref):
            return query("query.configuration_records", refs=[ref])["records"][0]

        def create(kind, payload):
            return query(
                kind + ".create",
                command_id=uuid4().hex,
                payload={**payload, "scope": "project:" + project},
            )["id"]

        select(original)
        config = query("query.project_configuration")["configuration"]
        role = "production.role.editor:1"
        prior = config["data"]["role_agent_bindings"]
        agent = read(prior[role])
        cap = read(agent["capability_ref"])
        marker = "local-only-" + uuid4().hex
        private = create("skill", {"name": "Internal notes", "data": {"body": marker}})
        capability = create(
            "capability",
            {
                "name": cap["name"],
                "data": cap["data"],
                "model_ref": cap["model_ref"],
                "harness_ref": cap["harness_ref"],
                "tools": cap["tools"],
                "skills": [*cap["skills"], private],
                "role_refs": [role],
            },
        )
        editor = create(
            "agent",
            {
                "name": agent["name"],
                "role_ref": role,
                "data": agent["data"],
                "capability_ref": capability,
            },
        )
        binding = query(
            "project.configuration.update",
            target=project,
            command_id=uuid4().hex,
            expected_revision=query("query.workspace")["active_project"]["revision"],
            payload={
                **config["data"],
                "source_configuration_id": config["id"],
                "role_agent_bindings": {**prior, role: editor},
            },
        )
        base = original / ".model.json"

        def recompile(name, conflict):
            next_model = json.loads(base.read_text())
            next_model["domain"].update(version="1.0.1", revision=2)
            next_model["deliveries"]["receipt"]["name"] = "Receipt"
            if conflict:
                next_model["roles"]["editor"] = "Changed job"
            input_path = out / (name + ".json")
            input_path.write_text(json.dumps(next_model))
            report = run_cli(
                sdk,
                "compile-model",
                input_path,
                "--base-model",
                base,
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
                    "项目方法需要逐项决定" in report
                    and "/roles/editor" in report
                    and marker not in report
                ), report

        recompile("conflict", True)
        recompile("updated", False)
        updated = out / "updated"
        candidate = out / "updated.zip"
        run_cli(sdk, "build", updated, "--out", candidate, cwd=out)
        with ZipFile(candidate) as package:
            for name in package.namelist():
                raw = package.read(name)
                assert marker.encode() not in raw and private.encode() not in raw, name
        epoch = activate(c, install(c, candidate))
        assert (
            query("query.project_configuration")["configuration"]["id"] == binding["id"]
        )
        adopted = select(updated)
        after = query("query.project_configuration")["configuration"]
        editor2 = read(after["data"]["role_agent_bindings"]["production.role.editor:2"])
        cap2 = read(editor2["capability_ref"])
        assert cap2["skills"] == ["production.skill.proof:2", private]
        assert read(private)["data"]["body"] == marker
        assert editor2["scope"] == cap2["scope"] == "project:" + project
        # A subsequent generation must still identify the preserved method
        # independently from any versioned package Skill.
        current_model = updated / ".model.json"
        next_version = json.loads(current_model.read_text())
        next_version["domain"].update(revision=3, version="1.0.2")
        next_version["deliveries"]["receipt"]["name"] = "Revised receipt"
        later = out / "later.json"
        later.write_text(json.dumps(next_version))
        run_cli(
            sdk,
            "compile-model",
            later,
            "--base-model",
            current_model,
            "--url",
            url,
            "--project",
            project,
            "--out",
            out / "later",
            cwd=out,
        )
        [retained] = json.loads((out / "later/.model-merge.json").read_text())[
            "selection"
        ]["methods"]
        assert retained["items"][0]["ref"] == private
        file = out / "adopted.json"
        file.write_text(json.dumps(adopted))
        select(updated, "--rollback", file)
        restored = query("query.project_configuration")["configuration"]
        assert restored["data"]["role_agent_bindings"][role] == editor
        report = {
            "fixture": "synthetic project method",
            "scope": "goal-team",
            "project_id": project,
            "selection": binding["id"],
            "candidate": after["id"],
            "rollback": restored["id"],
            "personal_skill_preserved": True,
            "same_role_conflict_blocked": True,
            "no_export": True,
        }
        (out / "verified.json").write_text(json.dumps(report, indent=2))
        print(
            "Verified local method retention, conflict rejection, privacy and rollback"
        )
    finally:
        stop(child)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--host", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--sdk", type=Path, default=ROOT / "sdk/domain")
    args = parser.parse_args()
    test(args.host.resolve(), args.output.resolve(), args.sdk.resolve())
