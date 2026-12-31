"""Start and verify an independent manager consultation on a service-live Host.

Use the private deployment prepared by service_lifecycle_live. The operator
handles all approvals and replies at the workbench. No synthetic service
receipts, planned outcomes, agent messages or customer answers are inserted.
"""

import argparse
import json
import uuid
from pathlib import Path

from service_lifecycle_live import check_root, load, save

SOURCE = "software-development.intake"
SHIPPED = json.loads(
    (
        Path(__file__).resolve().parents[2]
        / "plugins/software-development/catalog/defaults.json"
    ).read_text()
)
ROUTES = {
    "business-clarification": "clarification",
    "model-review": "model_review",
}
# The team managers the package ships, whatever their revision.
MANAGERS = {
    f"{agent['identity']}:{agent['revision']}"
    for agent in map(
        json.loads,
        (
            path.read_text()
            for path in (
                Path(__file__).resolve().parents[2]
                / "plugins/software-development/catalog/agents"
            ).glob("*.json")
        ),
    )
    if agent["identity"]
    in {
        "software-development.agent-gpt-6-2-sol-team-manager",
        "software-development.agent-team-manager-pi-glm-5-3-flash",
    }
}


def prepare(client, provider, project, service):
    """Register a private dependency for the selected source project only."""
    return client.call(
        "service.bind",
        project_id=project,
        service=SOURCE,
        version=1,
        source="workflow",
        target_project_id=provider,
        target_service=service,
        target_version=1,
        enabled=True,
    )["binding_id"]


def start(client, scope, service, owner, requirement):
    config = client.call("query.project_configuration", **scope, view="selection")[
        "configuration"
    ]["data"]
    assert config["orchestration"]["mode"] in {"agent-auto", "agent-workflow"}
    assert (
        config["role_agent_bindings"]["software-development.role-team-manager:3"]
        in MANAGERS
    )
    target = {
        "project_id": scope["project_id"],
        "epoch": scope["domain_epoch"],
        "domain_id": "software-development",
        "entity_id": owner,
    }
    row = client.call(
        "domain.entity.put",
        **target,
        expected_revision=0,
        command_id="consult-create:" + owner,
        type_ref="software-development.feature:1",
        data={
            "title": "独立研发的单项业务咨询",
            "initial_requirement": (
                f"研发团队负责本次工作。请主管在派发需求分析前，向 {service} "
                "提出一次独立业务委托，核对并签收结果后由原步骤采用。"
                "实际歧义沿原单请业务方决定。保留项目的既有验收和审批。\n" + requirement
            ),
            "origin": {"kind": "manual"},
        },
    )
    # A managed-delivery test deployment can use another project default.
    # Pin this independent Feature only; preserve its actual agent bindings.
    if config["workflow_ref"] != SHIPPED["workflow_ref"]:
        client.call(
            "work.configuration.update",
            **scope,
            target=owner,
            expected_revision=row["revision"],
            command_id="consult-config:" + owner,
            payload={
                "workflow_ref": SHIPPED["workflow_ref"],
                "standard_ref": SHIPPED["standard_ref"],
            },
        )
        row = client.call("query.domain.entity", **target)
    result = client.call(
        "domain.workflow.start",
        **target,
        expected_revision=row["revision"],
        command_id="consult-launch:" + owner,
    )
    assert result["owner_id"] == owner
    return result["execution_id"]


def verify(client, scope, provider, service, case, *, question, completed):
    """Resolve both original records and prove the provider's exact result was used."""
    owner = case["owner"]
    origin = client.call(
        "query.workflow_instance", **scope, owner_id=owner, view="detail"
    )
    runtime = origin["runtime"]
    root = runtime["root_instance_id"]
    assert runtime["owner_id"] == owner and root == case["workflow"]
    controller = client.call("query.orchestration", **scope, root_instance_id=root)[
        "record"
    ]
    assert controller["data"]["owner_id"] == owner
    tickets = client.call(
        "query.workflow_delegation", project_id=scope["project_id"], root=root
    )["items"]
    (row,) = [item["value"] for item in tickets if item["value"].get("service_origin")]
    assert row["parent"] is None
    assert row["status"] == "accepted" and row["reviewer"].startswith(
        "controller:" + controller["id"] + ":"
    )
    assert row["service_origin"]["binding_id"] == case["binding_id"]
    assert (
        row["service_origin"]["service"] == service
        and row["service_origin"]["version"] == 1
    )
    tree = client.call(
        "service.trace",
        project_id=scope["project_id"],
        service=SOURCE,
        version=1,
        request_id=row["id"],
    )
    (edge,) = tree["children"]
    child = edge["request"]
    assert edge["adopted"] and edge["binding_id"] == case["binding_id"]
    assert child["status"] == "completed" and child["project_id"] == provider
    assert child["service"] == service and child["request_id"] == row["target_root"]
    assert not child["children"] and not child["ticket"]
    (other,) = child["workflows"]
    if question:
        answer = row["last_answer"]
        assert answer["input"] and not answer.get("evidence")
        (reply,) = [
            d
            for d in child["decisions"]
            if d["interaction_id"] == answer["question_id"]
        ]
        assert reply["subject"] == answer["subject"] and reply["action"] == "answer"
    detail = client.call(
        "query.workflow_instance",
        project_id=provider,
        domain_epoch=client.call("query.domain.active", domain_id="domain-onboarding")[
            "epoch"
        ],
        id=other,
        view="detail",
    )
    assert (
        detail["runtime"]["owner_id"] == child["request_id"]
        and detail["runtime"]["status"] == "completed"
    )
    assert not client.call(
        "query.workflow_delegation", project_id=provider, root=other
    )["items"]
    receipt = row["report"]
    assert (
        receipt["request_id"] == child["request_id"]
        and receipt["kind"] == "domain.service"
    )
    result = receipt["result"]
    delivery = result["delivery"]
    assert delivery["workflow_id"] == other
    assert (
        delivery["delivery_ref"]
        == "domain-onboarding." + ROUTES[service.split(".")[-1]] + "_result:1"
    )
    source = detail["outputs"][delivery["output_id"]]
    for key in ["execution_id", "delivery_ref", "input_digest"]:
        assert source[key] == delivery[key]
    for key in ["spec_refs", "value_digest"]:
        assert source["provenance"][key] == delivery[key] and delivery[key]
    assert {k: v for k, v in result.items() if k != "delivery"} == source["value"]
    (step,) = [s for s in runtime["steps"] if s["node_id"] == row["node"]]
    (adopted,) = [
        a
        for a in step["runtime_context"]["service_results"]
        if a["delegation_id"] == row["id"]
    ]
    assert (
        adopted["report_digest"] == row["report_digest"] and adopted["result"] == result
    )
    if completed:
        assert runtime["status"] == "completed"
    return {
        "owner": owner,
        "workflow": root,
        "status": runtime["status"],
        "consultation": service,
        "delegation_id": row["id"],
        "provider_workflow": other,
        "output_id": delivery["output_id"],
        "consumer_execution": step["id"],
        "report_digest": row["report_digest"],
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=("start", "verify"))
    parser.add_argument("--root", type=Path, required=True)
    parser.add_argument("--service", choices=ROUTES, default="business-clarification")
    parser.add_argument(
        "--requirement",
        type=Path,
        help="Synthetic requirements for this private deployment",
    )
    parser.add_argument("--require-question", action="store_true")
    parser.add_argument("--require-completed", action="store_true")
    args = parser.parse_args()
    if not __debug__:
        parser.error("Assertions must be enabled")
    root, client = check_root(args.root)
    project = load(root / "target.json")["project_id"]
    provider = load(root / "lifecycle/source.json")["project_id"]
    scope = {
        "project_id": project,
        "domain_epoch": client.call(
            "query.domain.active", domain_id="software-development"
        )["epoch"],
    }
    service = "domain-onboarding." + args.service
    folder = root / "consultations" / args.service
    path = folder / "case.json"
    if args.action == "start":
        if not args.requirement or not (goal := args.requirement.read_text().strip()):
            parser.error("Specify --requirement with the approved test case")
        folder.mkdir(mode=0o700, parents=True, exist_ok=True)
        binding = prepare(client, provider, project, service)
        if not path.exists():
            with path.open("x") as out:
                json.dump(
                    {
                        "owner": str(uuid.uuid4()),
                        "binding_id": binding,
                        "project": project,
                        "provider": provider,
                    },
                    out,
                )
        case = load(path)
        assert (case["binding_id"], case["project"], case["provider"]) == (
            binding,
            project,
            provider,
        )
        if not case.get("workflow"):
            case["workflow"] = start(client, scope, service, case["owner"], goal)
            save(path, case)
        print(json.dumps(case))
    else:
        report = verify(
            client,
            scope,
            provider,
            service,
            load(path),
            question=args.require_question,
            completed=args.require_completed,
        )
        save(folder / "verified.json", report)
        print(json.dumps(report))


if __name__ == "__main__":
    main()
