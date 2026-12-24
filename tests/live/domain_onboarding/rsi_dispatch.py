"""Check a supervisor's real Workflow change against paired task receipts in a local project."""

import argparse
from pathlib import Path
from uuid import uuid4

from rsi import Client, read, revision, write

FIELD = "/steps/0/executor/arguments/target/source/pointer"


def verification_cases():
    def task(event, cached, receipt, fallback):
        return {
            "routing": {
                "event": event,
                "cached": cached,
                "receipt": receipt,
                "fallback": fallback,
            }
        }

    cases = []
    for i, (kind, params) in enumerate(
        zip(
            ("original", "holdout", "holdout", "retained", "retained"),
            (
                ("duplicate", "crew-A", "crew-B", "crew-A"),
                ("timeout", "crew-C", "crew-D", "crew-F"),
                ("supplement", "crew-G", "crew-G", "crew-A"),
                ("regular", "crew-P", "crew-P", "crew-P"),
                ("new", "crew-T", "crew-T", "crew-K"),
            ),
            strict=True,
        )
    ):
        cases.append(
            {
                "key": f"case-{i}",
                "class": kind,
                "baseline_passes": i >= 2,
                "inputs": task(*params),
                "checks": [
                    {
                        "step": "route",
                        "port": "receipt",
                        "pointer": "/target",
                        "equals": params[2],
                    }
                ],
            }
        )

    return cases


def dispatch_trial(base: Path):
    out = base / "dispatch"
    out.mkdir(mode=0o700, exist_ok=True)
    addr = read(base / "ready.json")["url"]
    active = read(base / "active.json")
    epoch = active["epoch"]
    roles = active["defaults"]["role_agent_bindings"]
    role = active["defaults"]["orchestrator_role_ref"]
    agent = roles[role]
    reviewer = roles["domain-onboarding.role.engineer:1"]

    def record(key, produce):
        path = out / (key + ".json")
        if not path.exists():
            write(path, produce())
        return read(path)

    project = record(
        "project",
        lambda: Client(addr).rpc(
            "domain.project.create",
            {
                "epoch": epoch,
                "command_id": uuid4().hex,
                "title": "RSI 试验 · 派单工作流",
            },
        ),
    )["id"]
    c = Client(addr, project, domain_epoch=epoch)
    spec = record(
        "spec",
        lambda: c.command(
            "spec.create",
            payload={
                "name": "派单归属检查",
                "data": {
                    "schema_version": 3,
                    "body": "仅依据有效的受理回执识别目标处理组；不得重复派发。",
                    "checks": [
                        {
                            "key": "dispatch",
                            "name": "确认受理组",
                            "instructions": "核对受理回执记录的派单组。",
                        }
                    ],
                },
            },
        ),
    )["id"]

    def delivery(name, fields):
        schema = {
            "type": "object",
            "properties": {k: {"type": "string"} for k in fields},
            "required": fields,
            "additionalProperties": False,
        }
        return c.command(
            "delivery_type.create",
            payload={
                "name": name,
                "spec_refs": [spec],
                "data": {"format": "json", "content_schema": schema},
            },
        )

    d_input = record(
        "source",
        lambda: delivery("派单来源", ["cached", "receipt", "fallback", "event"]),
    )["id"]
    d_result = record("result", lambda: delivery("实际派单", ["target"]))["id"]
    document = {
        "schema_version": 6,
        "stages": [{"key": "route", "name": "派单"}],
        "inputs": {"routing": {"delivery_ref": d_input}},
        "steps": [
            {
                "key": "route",
                "stage": "route",
                "name": "记录派单归属",
                "executor": {
                    "type": "tool",
                    "tool_ref": "builtin-tool-materials-capture:2",
                    "arguments": {
                        "target": {
                            "type": "source",
                            "source": {
                                "step": "$input",
                                "port": "routing",
                                "pointer": "/cached",
                            },
                        }
                    },
                    "output_mapping": {"receipt": "/inputs"},
                },
                "outputs": {"receipt": {"delivery_ref": d_result}},
                "spec_refs": [spec],
            }
        ],
    }
    draft = record(
        "draft",
        lambda: c.command(
            "workflow.create", payload={"name": "本地派单登记", "document": document}
        ),
    )
    flow = record(
        "workflow",
        lambda: c.command("workflow.publish", draft["id"], draft["revision"]),
    )["id"]
    record(
        "selection",
        lambda: c.command(
            "project.configuration.update",
            project,
            revision(c),
            {
                "workflow_ref": flow,
                "role_agent_bindings": {role: agent},
                "orchestration": {"mode": "rust"},
                "rsi": {
                    "provide": True,
                    "receive": True,
                    "auto_reflect": True,
                    "auto_adopt": False,
                },
            },
        ),
    )

    cases = verification_cases()

    def execute(config, payload):
        return c.command(
            "workflow.start",
            project,
            revision(c),
            {"work_configuration_ref": config, "inputs": payload},
        )

    def observe(run):
        key = run["id"]
        done = c.wait(
            lambda: c.rpc("query.workflow_instance", {"id": key})["record"]["data"],
            lambda d: d["status"] in {"completed", "failed", "cancelled"},
            240,
        )
        assert done["status"] == "completed"
        result = c.rpc(
            "workflow.outputs.read",
            {"id": key, "ids": list(done["steps"][-1]["outputs"].values())},
        )
        return {"data": done, "outputs": result}

    initial = record(
        "before",
        lambda: execute(read(out / "selection.json")["id"], cases[0]["inputs"]),
    )
    wrong = record("observed", lambda: observe(initial))
    assert wrong["outputs"]["outputs"][0]["data"]["value"] == {"target": "crew-A"}
    policy = {
        "enabled": True,
        "proposer_ref": agent,
        "baseline_ref": flow,
        "max_attempts": 1,
        "failure_step": "route",
        "failure_code": "invalid_output",
        "proposal_workflow_ref": "@kernel",
        "feedback_workflow_ref": "@kernel",
        "required_skill_refs": ["domain-onboarding.skill.coordinator:24"],
        "editable_fields": {FIELD: ["/receipt", "/fallback"]},
        "evaluation": {
            "reviewer_ref": reviewer,
            "review_workflow_ref": "@kernel",
            "repetitions": 3,
            "max_tokens": 1600000,
            "max_elapsed_ms": 2700000,
        },
        "verification_cases": cases,
    }

    def reject_protected():
        invalid = {
            **policy,
            "editable_fields": {"/steps/0/confirmation": ["automatic"]},
        }
        try:
            c.command("workflow.improvement.configure", project, 0, invalid)
        except RuntimeError as error:
            assert "只能列出基线中已有的工具参数和有限候选值" in str(error)
            return {"path": "/steps/0/confirmation", "rejection": str(error)}
        raise AssertionError("A governance field cannot be delegated to RSI")

    if not (out / "policy.json").exists():
        record("protected", reject_protected)
    record(
        "policy",
        lambda: c.command("workflow.improvement.configure", project, 0, policy),
    )
    sid = record(
        "session",
        lambda: c.command(
            "session.open",
            project,
            revision(c),
            {"agent": agent, "force_new": True, "work_type": "discussion"},
        ),
    )["id"]

    def detail():
        return c.rpc("query.session", {"id": sid})

    first = record(
        "initial",
        lambda: c.command(
            "conversation.send",
            sid,
            detail()["session"]["revision"],
            {
                "client_message_id": uuid4().hex,
                "input": "一次重复派单回执里目标为 crew-B，登记流程却按旧缓存记为 crew-A。请用一句话说明应如何核对，不执行实际派单。",
            },
        ),
    )
    entry = record(
        "discussion",
        lambda: c.wait(
            detail,
            lambda d: any(
                t["id"] == first["id"]
                and t["status"]
                in ("completed", "cancelled", "failed", "needs_reconciliation")
                for t in d["turns"]
            ),
            300,
        ),
    )
    assert (
        next(t for t in entry["turns"] if t["id"] == first["id"])["status"]
        == "completed"
    )

    def getref():
        def used(r):
            return (
                r.get("session_id") == sid
                and r.get("turn_id") == first["id"]
                and r.get("kind") == "conversation_completed"
            )

        d = c.wait(
            lambda: c.rpc(
                "query.role_experience",
                {"role_id": role.rsplit(":", 1)[0], "limit": 20},
            ),
            lambda d: any(used(r) for r in d["records"]),
            60,
        )
        return next(r for r in d["records"] if used(r))

    ref = record("experience", getref)
    response = record(
        "admission",
        lambda: c.command(
            "conversation.send",
            sid,
            detail()["session"]["revision"],
            {
                "client_message_id": uuid4().hex,
                "workflow_improvement": True,
                "experience_refs": [
                    {"source_project_id": project, "snapshot_id": ref["snapshot_id"]}
                ],
                "input": "请根据本次登记的错误改进派单流程。核实权威受理回执的实际归属，缓存与兜底选项都不能作为受理依据。不增加派发动作，不改审批。",
            },
        ),
    )
    print("workflow improvement", response["workflow_improvement_id"], flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--output", type=Path, required=True)
    dispatch_trial(parser.parse_args().output.resolve())
