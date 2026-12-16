"""Exercise lifecycle through a disposable Host, or an isolated live engineering run."""

import argparse
import json
import tempfile
import time
from pathlib import Path

from domain_model_contract import install
from domain_services import Client, External, start, stop, uid, wait
from service_lifecycle_web import visit
from workbench_services import configure

DOMAIN = "domain-onboarding"
SERVICE = DOMAIN + ".lifecycle"
SCOPE = {"service": SERVICE, "version": 1}
FLOW = DOMAIN + ".onboarding:3"


def grant(
    client, scope, role="requester", subject="applicant", source="site", **options
):
    record = client.call(
        "service.grant", **scope, subject=subject, source=source, role=role, **options
    )
    person = External(client.origin, scope, record["token"])
    person.grant_id = record["grant_id"]
    return person


def create(client, archive):
    package = install(client, archive)
    current = client.call("query.domain.active", domain_id=DOMAIN)
    epoch = client.call(
        "domain.activate", digest=package["digest"], epoch=current["epoch"]
    )["epoch"]
    pid = client.call(
        "domain.project.create",
        domain_id=DOMAIN,
        epoch=epoch,
        title="领域服务接入与交接",
        command_id=uid(),
    )["id"]
    return {"project_id": pid, "domain_epoch": epoch}


def basic(binary, archive, out, site=False):
    with tempfile.TemporaryDirectory(prefix="service-lifecycle-") as tmp:
        host, origin = start(binary, Path(tmp) / "data", None, out)
        try:
            client = Client(origin)
            project = create(client, archive)
            pid, epoch = project["project_id"], project["domain_epoch"]
            scope = {"project_id": pid, **SCOPE}
            configure(
                client,
                False,
                epoch,
                pid,
                dict(scope, service=DOMAIN + ".intake"),
                "matter",
            )
            client.call("service.publish", **scope)
            person = grant(client, scope)
            data = {
                "title": "首个接入样例",
                "request": "按工区汇总，保留原始记录。",
                "intent": "create",
                "frontend": "headless",
                "delivery_modes": ["none"],
            }
            args = {
                "request_key": uid(),
                "interaction_mode": "interactive",
                "input": data,
            }
            if site:
                created = visit(person, out / "admission", input=data)
            else:
                created = person.rpc("submit", **args)
                assert person.rpc("submit", **args) == created
            rid = created["request_id"]
            deadline = time.monotonic() + 30
            while True:
                state = person.rpc("get", request_id=rid)
                if (
                    state["status"] not in {"running", "queued"}
                    or time.monotonic() > deadline
                ):
                    raise AssertionError(
                        (state["status"], state.get("progress"), state.get("error"))
                    )
                rows = client.call(
                    "query.domain.entities",
                    epoch=epoch,
                    project_id=pid,
                    types=[FLOW, DOMAIN + ".tracking:1"],
                )["records"]
                if len(rows) == 2 and (state.get("progress") or {}).get(
                    "workflow_status"
                ):
                    break
                time.sleep(0.35)
            assert {row["type_ref"] for row in rows} == {FLOW, DOMAIN + ".tracking:1"}
            assert next(row for row in rows if row["type_ref"] == FLOW)["id"] == rid
            root = next(
                row["data"]["execution"] for row in rows if row["type_ref"] != FLOW
            )
            view = client.call("query.workflow_release", project_id=pid, root=root)
            assert view["progress"]["workflow_ref"] == FLOW, view["progress"]
            assert view["progress"]["standard_ref"] == DOMAIN + ".standard:9"
            runtime = client.call("query.workflow_instance", **project, id=root)[
                "runtime"
            ]
            plan = runtime["plan"]["document"]
            review = plan["review_policies"]["review"]
            assert review["review_step"] == "review"
            steps = {row["key"]: row for row in plan["steps"]}
            frozen_fields = {
                "/blueprint",
                "/contract",
                "/model_revision",
                "/changes",
                "/delivery_route",
                "/verification",
            }
            for key in ("outline", "review", "definition"):
                instructions = steps[key]["task_instructions"]
                assert "顶层 workflows 至少填写一条业务流程说明" in instructions
                assert "extension.workflows=[]" in instructions
                assert "无工作流的服务 workflows=[]" not in instructions
            rules = steps["definition"]["completion"]["rules"]
            assert {
                r["left"]["pointer"] for r in rules if r["op"] == "same"
            } == frozen_fields
            for rule in rules:
                if rule["op"] == "same":
                    assert rule["left"]["step"] == "outline"
                    assert rule["right"] == {**rule["left"], "step": "definition"}
            assert steps["implement"]["completion"] == {
                "op": "same",
                "left": {
                    "step": "definition",
                    "port": "result",
                    "pointer": "/delivery_route",
                },
                "right": {"step": "implement", "port": "result", "pointer": "/route"},
            }
            for method in ("query.workflow_delegation", "workflow.delegation.offer"):
                assert method in steps["implement"]["task_instructions"]
            assert steps["review"]["completion"] == {
                "op": "equals",
                "source": {"step": "review", "port": "result", "pointer": "/missing"},
                "value": [],
            }
            assert review["rejected_when"] == {
                "op": "exists",
                "source": {"step": "review", "port": "result", "pointer": "/missing/0"},
            }
            assert not review.get("allow_human_approval")
            assert plan["rework_policies"][review["rework_policy"]] == {
                "entry_step": "interview",
                "allowed_targets": ["producer_step"],
                "max_reworks": 5,
            }
            command = {"request_id": rid, "command_id": uid()}
            if site:
                visit(person, out / "cancel", id=rid, action="cancel")
            else:
                assert person.rpc("cancel", **command) == person.rpc(
                    "cancel", **command
                )
            result = wait(person, rid, ["cancelled"], timeout=30)
            print(
                json.dumps(
                    {
                        "request_id": rid,
                        "root": root,
                        "workflow_ref": FLOW,
                        "status": result["status"],
                    }
                )
            )
        finally:
            stop(host)


if __name__ == "__main__":
    p = argparse.ArgumentParser()
    p.add_argument("--host", type=Path, required=True)
    p.add_argument("--archive", type=Path, required=True)
    p.add_argument("--output", type=Path, required=True)
    p.add_argument("--site", action="store_true")
    args = p.parse_args()
    args.output.mkdir(parents=True, exist_ok=True)
    basic(args.host.resolve(), args.archive.resolve(), args.output.resolve(), args.site)
