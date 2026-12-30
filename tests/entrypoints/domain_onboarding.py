"""Isolated onboarding package smoke. Never contacts a real model or a live project."""

import argparse
import base64
import sys
from pathlib import Path
from uuid import uuid4

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "sdk/domain/lib/materials"))
from trial import isolated_host
from domain_client import onboarding_type


def check(client, archive):
    import json
    import zipfile

    with zipfile.ZipFile(archive) as package:

        def definitions(kind):
            return [
                json.loads(package.read(file))
                for file in package.namelist()
                if file.startswith("configurations/" + kind + "/")
                and file.endswith(".json")
            ]

        revisions = sorted(definitions("workflow"), key=lambda r: r["revision"])
        workflows = {r["identity"]: r for r in revisions}
        # The unified package no longer ships the stand-alone workflows.
        # Check those historical contracts against the pinned pre-unification archive.
        with zipfile.ZipFile(ROOT / "tests/fixtures/domain-packages/domain-onboarding-current.zip") as legacy:
            historical = {
                row["identity"]: row
                for name in legacy.namelist() if name.startswith("configurations/workflow/")
                for row in [json.loads(legacy.read(name))]
            }
        assert historical["domain-onboarding.discovery"]["revision"] == 2
        assert "decision-source:definition" in historical["domain-onboarding.engineering"]["data"]["steps"][0]["tags"]
        packaged = json.loads(package.read("configurations/defaults.json"))
        current = workflows["domain-onboarding.onboarding"]
        assert packaged["workflow_ref"] == f"{current['identity']}:{current['revision']}"
        standard = max(r["revision"] for r in definitions("standard") if r["identity"] == "domain-onboarding.standard")
        assert packaged["standard_ref"] == f"domain-onboarding.standard:{standard}"
        plan = workflows["domain-onboarding.onboarding"]["data"]
        assert [s["key"] for s in plan["stages"]] == [
            "define",
            "develop",
            "trial",
            "promote",
        ]
        operations = {s["key"]: s for s in plan["steps"]}
        prepare = operations["prepare_repository"]
        assert prepare["executor"]["role_ref"] == "domain-onboarding.role.engineer:1"
        assert prepare["inputs"]["repository_request"]["source"] == {
            "step": "$input", "port": "request", "pointer": ""
        }
        assert "prepare_repository" in operations["outline"]["dependencies"]
        assert "engineering.git/1" in json.loads(package.read("manifest.json"))["requires"]["extensions"]
        latest_engineers = {
            r["identity"]: r
            for r in sorted(definitions("capability"), key=lambda r: r["revision"])
            if r.get("role_refs") == ["domain-onboarding.role.engineer:1"]
        }
        assert latest_engineers
        for capability in latest_engineers.values():
            assert "engineering-tool-repository-prepare:1" in capability["tools"]
        coordinator = max(
            (r for r in definitions("skill") if r["identity"] == "domain-onboarding.skill.coordinator"),
            key=lambda r: r["revision"],
        )["data"]["body"]
        for field in ("possible_actions", "workflow.controller.wait", "workflow.step.accept"):
            assert field in coordinator
        handoff = operations["implement"]["task_instructions"]
        for field in (
            "retry_instruction.latest_delegations",
            "repair_history",
            "data.repair_of",
            "delegation_id",
            "report_digest",
            "defect",
        ):
            assert field in handoff
        review = operations["verify_delivery"]
        assert "delegation-join" in review["tags"]
        skills = {f"{r['identity']}:{r['revision']}": r["data"]["body"] for r in definitions("skill")}
        review_guide = review["task_instructions"] + "\n".join(skills[ref] for ref in review["required_skill_refs"])
        assert "report.package.acceptance_receipt" in review["task_instructions"]
        for field in (
            "latest_by_key",
            "implementation.delegation_id",
            "query.workflow_delegation",
            "request_revision",
            "status=accepted",
            "report_digest",
            "report.package",
            "repair_of",
        ):
            assert field in review_guide, field
        capabilities = {
            f"{row['identity']}:{row['revision']}": row["tools"]
            for row in definitions("capability")
        }
        agents = {
            row["identity"]: capabilities[row["capability_ref"]]
            for row in sorted(definitions("agent"), key=lambda row: row["revision"])
            if row["role_ref"] == review["executor"]["role_ref"]
        }
        inspect = "builtin-tool-workflow-delegation-inspect:1"
        for ref in (
            "domain-onboarding.agent.role.reviewer",
            "domain-onboarding.agent.role.reviewer.pi",
        ):
            assert [t for t in agents[ref] if "delegation" in t] == [inspect]
        assert [
            s["key"] for s in plan["steps"] if s.get("confirmation") == "human"
        ] == ["definition", "acceptance", "release"]
        for stage in plan["stages"]:
            dispatch = stage["dispatch"]
            primary = operations[dispatch["primary"]]
            for key in dispatch["reviews"]:
                reviewer = operations[key]["executor"]
                assert reviewer["type"] == "agent"
                assert reviewer["role_ref"] != primary["executor"].get("role_ref")
        assert plan["outputs"]["result"]["step"] == "handover"
        for step in plan["steps"]:
            if step["executor"]["type"] == "agent":
                assert step.get("required_skill_refs"), (
                    f"{step['key']} must bind required_skill_refs"
                )
                assert step.get("spec_refs"), f"{step['key']} must bind spec_refs"
                assert len(step["task_instructions"]) < 1000, (
                    f"{step['key']} task_instructions should stay concise when methodology lives in Skills"
                )
        assert (
            operations["build"]["executor"]["tool_ref"]
            == "builtin-tool-package-prepare:2"
        )
        assert "day" not in operations["build"]["executor"]["arguments"]
        assert "decision-source:current-definition" in operations["implement"]["tags"]
        for key in ("definition", "acceptance", "release"):
            assert "required-decision:" + key in operations[key]["tags"]
            assert operations[key]["allow_completion_override"] is False
        for key in ("implement", "acceptance", "release"):
            assert operations[key]["inputs"]["definition"]["source"] == {
                "step": "definition", "port": "result", "pointer": ""
            }
        assert operations["definition"]["inputs"]["findings"]["source"]["step"] == "review"
        assert "decision-audit:findings" in operations["definition"]["tags"]
        workflow = historical["domain-onboarding.intake"]
        discovery = historical["domain-onboarding.discovery"]["data"]["steps"]
        assert [s["key"] for s in discovery] == [
            "interview",
            "outline",
            "review",
            "definition",
        ]
        decision = discovery[-1]
        assert (
            decision["outputs"]["result"]["delivery_ref"]
            == "domain-onboarding.definition:3"
        )
        assert any(
            tag.startswith("decision-map:blueprint:") for tag in decision["tags"]
        )
        assert decision["confirmation"] == "human"
        assert "decision-audit:findings" in decision["tags"]
        assert decision["inputs"]["findings"]["source"]["step"] == "review"
        assert not decision["allow_completion_override"]
        required = [
            s for s in workflow["data"]["steps"] if s.get("confirmation") == "human"
        ]
        assert [s["key"] for s in required] == ["requirements", "acceptance", "release"]
        steps = {s["key"]: s for s in workflow["data"]["steps"]}
        assert "delegation-join" in steps["build"]["tags"]
        assert "decision-holdout:material.process" in steps["acceptance"]["tags"]
        assert "decision-preview:material.process" in steps["requirements"]["tags"]
        assert "decision-audit:findings" in steps["requirements"]["tags"]
        assert "decision-requirements:requirements" in steps["release"]["tags"]
        for name in ("implement", "acceptance", "release"):
            assert steps[name]["inputs"]["requirements"]["source"] == {
                "step": "requirements",
                "port": "result",
                "pointer": "",
            }
        findings = steps["requirements"]["inputs"]["findings"]
        assert findings["type"] == "source" and findings["source"] == {
            "step": "audit",
            "port": "result",
            "pointer": "",
        }
        for key in ("design", "audit", "requirements"):
            assert "understanding" in json.dumps(steps[key])
        for step in required:
            assert "required-decision:" + step["key"] in step["tags"]
            assert step["allow_completion_override"] is False
        deliveries = {
            source["identity"]: source["data"]["content_schema"]
            for source in sorted(
                definitions("delivery_type"), key=lambda r: r["revision"]
            )
        }
        from jsonschema import Draft202012Validator

        fields = deliveries["domain-onboarding.requirements"]["properties"]
        assert not Draft202012Validator(fields["open"]).is_valid(["unanswered"])
        topics = [
            "sources",
            "processing",
            "delivery",
            "exceptions",
            "engineering",
            "validation",
        ]
        checks = [{"topic": t, "evidence": "case file " + t} for t in topics]
        review = Draft202012Validator(deliveries["domain-onboarding.audit"])
        finding = {
            "topic": "processing",
            "id": "M1",
            "issue": "Unit mismatch",
            "impact": "Computation",
        }
        valid = {
            "checks": checks,
            "counterexamples": ["Lost unit"],
            "missing": [finding],
        }
        review.validate(valid)
        for key, invalid in [
            ("checks", checks[:-1]),
            ("counterexamples", []),
            ("missing", ["Unstructured"]),
        ]:
            assert not review.is_valid({**valid, key: invalid})
        response = Draft202012Validator(fields["resolutions"])
        valid_response = {
            "topic": "processing",
            "id": "M1",
            "resolution": "Kilograms",
            "evidence": "Sheet 1, C4",
        }
        response.validate([valid_response])
        assert not response.is_valid([{**valid_response, "evidence": ""}])
        coverage = Draft202012Validator(fields["coverage"])
        resolved = [{**row, "resolution": "Confirmed"} for row in checks]
        coverage.validate(resolved)
        for invalid in (resolved[:-1], ["Complete"], checks):
            assert not coverage.is_valid(invalid)
        assert "resolutions" in deliveries["domain-onboarding.requirements"]["required"]
        print(
            "PASS audit and requirements use typed per-topic evidence and an independent source"
        )
        for key, field in (
            ("requirements", "coverage"),
            ("requirements", "materials"),
            ("acceptance", "checks"),
            ("implementation", "evidence"),
        ):
            assert not Draft202012Validator(
                deliveries["domain-onboarding." + key]["properties"][field]
            ).is_valid([])
        capabilities = list({r["identity"]: r for r in sorted(definitions("capability"), key=lambda r: r["revision"])}.values())
        for step in operations.values():
            if step["executor"]["type"] == "agent":
                for cap in capabilities:
                    if cap["role_refs"] == [step["executor"]["role_ref"]]:
                        assert set(step["required_skill_refs"]) <= set(cap["skills"]), cap["identity"]
        suffixes = (".pi", ".dsh")
        base_identities = {
            "domain-onboarding.cap.plan.coordinator",
            "domain-onboarding.cap.role.analyst",
            "domain-onboarding.cap.role.architect",
            "domain-onboarding.cap.role.engineer",
            "domain-onboarding.cap.role.reviewer",
            "domain-onboarding.cap.role.tester",
            "domain-onboarding.cap.role.operations",
        }
        roles = [r for r in capabilities if r["identity"] in base_identities]
        alternatives = [r for r in capabilities if r["identity"].endswith(suffixes)]
        variants = [r for r in capabilities if r["identity"] not in base_identities]
        assert len({r["identity"] for r in roles}) == 7
        assert len(alternatives) == 7
        assert {r["identity"].rsplit(".", 1)[0] for r in alternatives} == base_identities
        for cap in alternatives:
            name, profile = cap["identity"].rsplit(".", 1)
            confined = name.split(".")[-1] in ("analyst", "architect", "engineer")
            assert profile == ("dsh" if confined else "pi")
            assert cap["harness_ref"] == (
                "builtin-harness-dsh-multi-provider:3"
                if confined
                else "builtin-harness-pi-managed:2"
            )
            assert cap["model_ref"] == "builtin-model-glm-5-3-flash:1"
        for cap in variants:
            name = cap["identity"].rsplit(".", 1)[0]
            assert name in base_identities, cap["identity"]
            original = max(
                (r for r in roles if r["identity"] == name), key=lambda r: r["revision"]
            )
            for field in ("skills", "spec_refs", "tools", "data"):
                assert cap.get(field) == original.get(field), (cap["identity"], field)
        cap_by_ref = {f"{r['identity']}:{r['revision']}": r for r in definitions("capability")}
        for role_id in base_identities:
            role_ref = role_id.replace(".cap.", ".") + ":1"
            role_caps = [r for r in capabilities if r["role_refs"] == [role_ref]]
            cap_pairs = {(r["harness_ref"], r["model_ref"]) for r in role_caps}
            assert len(cap_pairs) == 31, (role_ref, len(cap_pairs))
            role_agents = [
                a for a in definitions("agent") if a["role_ref"] == role_ref
            ]
            agent_pairs = {
                (
                    cap_by_ref[a["capability_ref"]]["harness_ref"],
                    cap_by_ref[a["capability_ref"]]["model_ref"],
                )
                for a in role_agents
            }
            assert agent_pairs == cap_pairs, (role_ref, len(agent_pairs))
        analyst = next(
            r
            for r in roles
            if r["identity"] == "domain-onboarding.cap.role.analyst"
        )
        assert operations["definition"]["required_skill_refs"]
        assert set(operations["definition"]["required_skill_refs"]) <= set(analyst["skills"])
        coverage = json.loads((ROOT / "scripts/check/role-coverage.json").read_text())["roles"]
        assert analyst["spec_refs"] == coverage["domain-onboarding.role.analyst"]["spec_refs"]
        assert "builtin-tool-material-process:6" in analyst["tools"]
        outline = deliveries["domain-onboarding.definition"]["properties"]
        assert "blueprint" in deliveries["domain-onboarding.definition"]["required"]
        assert not Draft202012Validator(outline["blueprint"]).is_valid({"items": []})
        for key in (
            "objects",
            "roles",
            "workflows",
            "capabilities",
            "deliveries",
            "acceptance",
        ):
            schema = Draft202012Validator(outline[key])
            assert schema.is_valid(["有依据的业务描述"])
            assert not schema.is_valid([]) and not schema.is_valid([{}])
        for role in roles:
            lead = role["identity"].split(".")[-1] in {
                "coordinator",
                "analyst",
                "architect",
            }
            assert ("gpt-6-2-sol-high" if lead else "glm-5-3-flash") in role[
                "model_ref"
            ]
            assert ("codex" in role["harness_ref"]) == lead
            assert role["skills"] and set(role["data"]["improvement"]["targets"]) == {
                "skill",
                "workflow",
            }
        assert len({role["harness_ref"] for role in roles}) == 5
    binary = base64.b64encode(archive.read_bytes()).decode()
    review = client.call("domain.review", archive=binary)
    installed = client.call(
        "domain.install", archive=binary, approved_review_digest=review["review_digest"]
    )
    current = client.call("query.domain.active")
    epoch = client.call(
        "domain.activate", digest=installed["digest"], epoch=current["epoch"]
    )["epoch"]
    defaults = client.call("query.domain.active")["defaults"]
    assert defaults["orchestration"]["mode"] == "agent_auto"
    assert len(defaults["role_agent_bindings"]) == 7
    assert defaults["workflow_ref"] == packaged["workflow_ref"]
    assert defaults["standard_ref"] == packaged["standard_ref"]
    project = client.call(
        "domain.project.create", epoch=epoch, title="接入初检", command_id=uuid4().hex
    )["id"]
    scope = {"project_id": project, "domain_epoch": epoch}
    active = client.call("query.workspace", **scope)["active_project"]
    selection = {
        k: defaults[k]
        for k in (
            "standard_ref",
            "workflow_ref",
            "role_agent_bindings",
            "orchestration",
            "orchestrator_role_ref",
        )
    }
    client.call(
        "project.configuration.update",
        **scope,
        target=project,
        expected_revision=active["revision"],
        command_id=uuid4().hex,
        payload=selection,
    )
    case = {"project_id": project, "epoch": epoch, "entity_id": str(uuid4())}
    owner = client.call(
        "domain.entity.put",
        **case,
        expected_revision=0,
        command_id=uuid4().hex,
        type_ref=onboarding_type(archive, defaults["workflow_ref"]),
        data={
            "title": "现场记录",
            "request": "手写记录转成文本交付。需要的材料请先问我。",
            "materials": [],
        },
    )
    cfg = client.call(
        "query.work_configuration", **scope, owner_id=owner["id"], view="start"
    )["configuration"]
    assert cfg["data"]["orchestration"]["mode"] == "agent_auto"
    start = dict(
        **case,
        command_id=uuid4().hex,
        expected_revision=owner["revision"],
        work_configuration_ref=cfg["id"],
    )
    run = client.call("domain.workflow.start", **start)
    assert client.call("domain.workflow.start", **start) == run
    execution = run["execution_id"]
    record = client.call(
        "query.orchestration",
        **scope,
        owner_id=owner["id"],
        view="current",
        workspace_only=False,
    )["record"]
    assert execution in (
        record["data"].get("planning_instance_id"),
        record["data"].get("root_instance_id"),
    ), record
    state = client.call("query.workflow_release", **scope, root=execution)
    assert not state["items"]
    stats = client.call("query.project_workflow_summary", **scope, view="usage")
    if record["data"].get("root_instance_id"):
        assert (
            len(state["progress"]["stages"]) == 4
            and state["progress"]["mode"] == "agent_auto"
        ), state["progress"]
        assert stats["usage"][defaults["workflow_ref"]]["count"] == 1, stats
    else:
        # A reservation is not an executed workflow. No synthetic admission
        # should be counted while the planning agent is still preparing it.
        assert (
            record["data"]["agent_revision_id"]
            == defaults["role_agent_bindings"][defaults["orchestrator_role_ref"]]
        )
        assert not state["progress"] and not stats["usage"], (state, stats)
    link = client.call(
        "domain.entity.put",
        project_id=project,
        epoch=epoch,
        entity_id=execution,
        command_id=uuid4().hex,
        expected_revision=0,
        type_ref="domain-onboarding.tracking:1",
        data={"matter": owner["id"], "execution": execution},
    )
    assert link["data"]["execution"] == execution
    # A draft can be inspected and configured without granting approval or
    # starting a second workflow. The Host checks the signature at offer time.
    blueprint = json.loads(
        (ROOT / "tests/fixtures/domain-teams/pile-driving-report.json").read_text()
    )
    assert Draft202012Validator(outline["blueprint"]).is_valid(blueprint)
    item = client.call(
        "domain.entity.put",
        project_id=project,
        epoch=epoch,
        entity_id=str(uuid4()),
        command_id=uuid4().hex,
        expected_revision=0,
        type_ref="domain-onboarding.handoff:1",
        data={
            "title": "隔离交接草稿",
            "definition_root": execution,
            "definition": {"blueprint": blueprint},
            "confirmation": "unsigned",
            "destination": "synthetic",
            "environment": "本地合成样例",
        },
    )
    # Legacy handover drafts remain readable. Current projects configure the
    # unified workflow on a fresh intake instead of the retired engineering flow.
    saved_draft = client.call("query.domain.entity", project_id=project, epoch=epoch, entity_id=item["id"])
    assert saved_draft["data"]["confirmation"] == "unsigned"
    item = client.call(
        "domain.entity.put", project_id=project, epoch=epoch, entity_id=str(uuid4()),
        expected_revision=0, command_id=uuid4().hex,
        type_ref=onboarding_type(archive, defaults["workflow_ref"]),
        data={"title": "隔离接入草稿", "request": "核对交付范围", "materials": []},
    )
    client.call(
        "work.configuration.update",
        **scope,
        target=item["id"],
        expected_revision=item["revision"],
        command_id=uuid4().hex,
        payload={
            "standard_ref": defaults["standard_ref"],
            "workflow_ref": defaults["workflow_ref"],
        },
    )
    work = client.call(
        "query.work_configuration", **scope, owner_id=item["id"], view="start"
    )
    assert (
        work["configuration"]["data"]["workflow_ref"]
        == defaults["workflow_ref"]
    )
    print("PASS", project, execution, record["data"].get("status"))


def upgrade(client, previous, archive):
    """Upgrade a saved legacy project, then explicitly adopt and switch back."""

    def activate(path):
        binary = base64.b64encode(path.read_bytes()).decode()
        review = client.call("domain.review", archive=binary)
        installed = client.call(
            "domain.install",
            archive=binary,
            approved_review_digest=review["review_digest"],
        )
        client.call(
            "domain.activate",
            digest=installed["digest"],
            epoch=client.call("query.domain.active")["epoch"],
        )
        return client.call("query.domain.active")

    def selection(epoch):
        return client.call(
            "query.project_configuration",
            project_id=project,
            domain_epoch=epoch,
            view="selection",
        )["configuration"]

    def apply(active, source=None):
        scope = {"project_id": project, "domain_epoch": active["epoch"]}
        current = client.call("query.workspace", **scope)["active_project"]
        desired = {
            k: active["defaults"][k]
            for k in (
                "workflow_ref",
                "standard_ref",
                "orchestration",
                "orchestrator_role_ref",
                "role_agent_bindings",
            )
        }
        if source:
            desired["source_configuration_id"] = source["id"]
        result = client.call(
            "project.configuration.update",
            **scope,
            target=project,
            expected_revision=current["revision"],
            command_id=uuid4().hex,
            payload=desired,
        )
        saved = selection(active["epoch"])
        assert saved["id"] == result["id"]
        for key in ("workflow_ref", "standard_ref", "role_agent_bindings"):
            assert saved["data"][key] == desired[key]
        return saved

    legacy = activate(previous)
    assert legacy["defaults"]["workflow_ref"] == "domain-onboarding.discovery:2"
    project = client.call(
        "domain.project.create",
        epoch=legacy["epoch"],
        title="旧版迁移",
        command_id=uuid4().hex,
    )["id"]
    initial = apply(legacy)
    item = {"project_id": project, "entity_id": str(uuid4())}
    data = {"title": "旧业务草稿", "request": "待核实的原始说明", "materials": []}
    client.call(
        "domain.entity.put",
        **item,
        epoch=legacy["epoch"],
        expected_revision=0,
        command_id=uuid4().hex,
        type_ref="domain-onboarding.application:1",
        data=data,
    )
    active = activate(archive)
    assert selection(active["epoch"]) == initial
    onboarding_type(archive, active["defaults"]["workflow_ref"])
    before = client.call("query.domain.entity", **item, epoch=active["epoch"])
    assert before["data"] == data
    adopted = apply(active, initial)
    assert client.call("query.domain.entity", **item, epoch=active["epoch"]) == before
    apply({**legacy, "epoch": active["epoch"]}, adopted)
    assert client.call("query.domain.entity", **item, epoch=active["epoch"]) == before
    print(
        "PASS upgrade, explicit adoption, saved selection rollback and original draft",
        project,
    )


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--host", type=Path, required=True)
    parser.add_argument("--archive", type=Path, required=True)
    parser.add_argument(
        "--previous", type=Path, help="Optional 0.3.3 archive for isolated migration"
    )
    args = parser.parse_args()
    if args.previous:
        with isolated_host(args.host.resolve()) as client:
            upgrade(client, args.previous, args.archive)
    with isolated_host(args.host.resolve()) as client:
        check(client, args.archive)
