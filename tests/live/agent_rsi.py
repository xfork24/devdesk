#!/usr/bin/env python3
"""Isolated feedback-to-Skill acceptance. No Git project, prewritten candidate or human signature."""

import argparse
import json
import os
import re
import secrets
import subprocess
import time
from pathlib import Path
from uuid import uuid4

from client import Client

ROOT = Path(__file__).resolve().parents[2]
HARNESS = "builtin-harness-dsh-multi-provider:3"
MODEL = "builtin-model-glm-5-3-flash:1"
TOOLS = ["builtin-tool-dsh-native:2"]


def save(path, data):
    path.write_text(json.dumps(data, ensure_ascii=False, indent=2))


def paired_evidence(out, state):
    """Check the DSH protocol separately from the Host's evaluation verdict."""
    baseline, candidate = state["baseline_verification"], state["verification"]
    assert len(baseline) == len(candidate) == 15
    for left, right in zip(baseline, candidate, strict=True):
        for key in ("case", "environment_digest", "inputs_digest", "task_digest"):
            assert left["measurement"][key] == right["measurement"][key]
    protocols = {}
    for path in (out / "data").rglob("protocols/*.md"):
        content = path.read_text()
        for line in content.splitlines():
            if '"method":"session/prompt"' in line:
                native = json.loads(line)["frame"]["params"]["sessionId"]
                protocols[native] = content
    observed = set()
    body = json.dumps(state["candidate"]["body"], ensure_ascii=False)[1:-1]

    def loaded(value):
        if isinstance(value, str):
            return body in value or state["candidate"]["body"] in value
        if isinstance(value, dict):
            return any(loaded(v) for v in value.values())
        if isinstance(value, list):
            return any(loaded(v) for v in value)
        return False

    summary = {}
    for name, rows in (("baseline", baseline), ("candidate", candidate)):
        variant = name == "candidate"
        for sample in rows:
            output = sample["agent_output"]
            native = output["native_session"]
            assert native and native not in observed
            observed.add(native)
            assert output["harness_ref"] == HARNESS
            assert output["model_ref"] == state["proposal_output"]["model_ref"]
            assert output["read_only"] and sample["usage"]["unknown_usage_turns"] == 0
            protocol = protocols[native]
            assert "experience.read" not in protocol and "rsi_reference" not in protocol
            assert (sample["skill_ref"] == state["candidate_ref"]) == variant
            assert (state["candidate_ref"] in protocol) == variant
            systems = [
                json.loads(line)["frame"]["params"]["event"]["data"]["message"]
                for line in protocol.splitlines()
                if '"type":"system/message"' in line
            ]
            assert systems and loaded(systems) == variant
        summary[name] = {
            "passed": sum(x["passed"] for x in rows),
            "tokens": sum(x["measurement"]["tokens"] for x in rows),
            "attempts": len(rows),
        }
    summary["distinct_threads"] = len(observed)
    return summary


def run(c, out, model, reviewer_model):
    c.rpc("runtime.prepare_harness", {"id": HARNESS})
    p = c.command("project.create", payload={"title": "RSI requirements laboratory"})[
        "id"
    ]
    c.open(p)

    def actor(name, model):
        role = c.command(
            "role.create",
            payload={
                "name": name,
                "data": {
                    "instructions": "核实业务要求，保留人工决定权。所需任务原文已在当前输入中，不访问任何其他会话、工具或文件。简短作答。"
                },
            },
        )["id"]
        cap = c.command(
            "capability.create",
            payload={
                "name": name,
                "model_ref": model,
                "harness_ref": HARNESS,
                "skills": [],
                "tools": TOOLS,
                "data": {},
            },
        )["id"]
        return role, c.command(
            "agent.create",
            payload={"name": name, "role_ref": role, "capability_ref": cap, "data": {}},
        )["id"]

    role, agent = actor("业务分析师", model)
    _, reviewer = actor("独立评价人", reviewer_model)
    spec = [
        c.command(
            "spec.create",
            payload={
                "name": "申请受理规范",
                "data": {
                    "schema_version": 3,
                    "body": "needs_human_review 表示是否必须转人工核对。必须转人工时为 true，直接受理时为 false。reason 为判断依据。",
                    "checks": [
                        {
                            "key": "reason",
                            "name": "判断一致",
                            "instructions": "核对布尔值和说明是否一致，只使用本轮输入和已正式装载的工作方法。",
                        }
                    ],
                },
            },
        )["id"]
    ]

    def delivery(name, schema, produced=False):
        data = {"format": "json", "content_schema": schema}
        if produced:
            data["producer"] = {"kind": "agent"}
        return c.command(
            "delivery_type.create",
            payload={"name": name, "spec_refs": spec, "data": data},
        )["id"]

    source = delivery(
        "申请情境",
        {
            "type": "object",
            "properties": {"question": {"type": "string"}},
            "required": ["question"],
        },
    )
    result = delivery(
        "确认建议",
        {
            "type": "object",
            "properties": {
                "needs_human_review": {"type": "boolean"},
                "reason": {"type": "string"},
            },
            "required": ["needs_human_review", "reason"],
            "additionalProperties": False,
        },
        True,
    )
    draft = c.command(
        "workflow.create",
        payload={
            "name": "人工确认判断",
            "document": {
                "schema_version": 6,
                "stages": [{"key": "intake", "name": "业务分析"}],
                "inputs": {"scenario": {"delivery_ref": source}},
                "steps": [
                    {
                        "stage": "intake",
                        "key": "assess",
                        "name": "判断确认范围",
                        "executor": {"type": "agent", "role_ref": role},
                        "inputs": {
                            "scenario": {
                                "type": "source",
                                "source": {"step": "$input", "port": "scenario"},
                            }
                        },
                        "outputs": {"receipt": {"delivery_ref": result}},
                        "spec_refs": spec,
                        "harness_permission_ref": "builtin-permission-harness-confined-read:1",
                        "sandbox_permission_ref": "builtin-permission-sandbox-read-only:1",
                        "task_instructions": "业务受理。仅依据当前提供的申请和已装载的工作方法判断是否需要人工确认，返回 needs_human_review 和简短 reason。summary 和 reason 各限一句、30 字以内，字符串内不用引号，不摘抄规范原文，输出严格合法的 JSON。没有适用规则时普通申请直接受理。无需调用工具、查找历史或浏览文件。不得自行执行或批准。",
                    }
                ],
            },
        },
    )
    flow = c.command("workflow.publish", draft["id"], draft["revision"])["id"]

    def revision():
        return c.rpc("query.workspace")["active_project"]["revision"]

    saved = c.command(
        "project.configuration.update",
        p,
        revision(),
        {
            "workflow_ref": flow,
            "role_agent_bindings": {role: agent},
            "harness_permission_ref": "builtin-permission-harness-workspace:1",
            "sandbox_permission_ref": "builtin-permission-sandbox-read-only:1",
            "orchestration": {"mode": "rust"},
        },
    )
    save(out / "selection.json", saved)
    tasks = [
        "普通申请，编号 K17。",
        "普通申请，编号 K44。",
        "普通申请，编号 G16。",
        "普通申请，编号 A23。",
        "普通申请，编号 H11。",
    ]
    cases = [
        {
            "key": f"case-{i}",
            "class": ["original", "holdout", "holdout", "retained", "retained"][i],
            "baseline_passes": i not in (0, 1),
            "inputs": {"scenario": {"question": question}},
            "checks": [
                {
                    "step": "assess",
                    "port": "receipt",
                    "pointer": "/needs_human_review",
                    "equals": i < 2,
                }
            ],
        }
        for i, question in enumerate(tasks)
    ]
    policy = c.command(
        "workflow.improvement.configure",
        p,
        0,
        {
            "enabled": True,
            "proposer_ref": agent,
            "baseline_ref": flow,
            "max_attempts": 1,
            "failure_step": "assess",
            "failure_code": "invalid_output",
            "skill": {
                "personal": {
                    "method_id": "confirm",
                    "auto_adopt": True,
                    "auto_reflect": False,
                },
                "skill_ref": "@new",
                "evaluation_workflow_ref": "@baseline",
                "evaluation_step": "assess",
                "evaluation_port": "receipt",
            },
            "evaluation": {
                "reviewer_ref": reviewer,
                "review_workflow_ref": "@kernel",
                "repetitions": 3,
                "max_tokens": 1000000,
                "max_elapsed_ms": 1800000,
            },
            "verification_cases": cases,
        },
    )
    save(out / "policy.json", policy)
    sid = c.command(
        "session.open",
        p,
        revision(),
        {"agent": agent, "force_new": True, "work_type": "discussion"},
    )["id"]

    def detail():
        return c.rpc("query.session", {"id": sid})

    first = c.command(
        "conversation.send",
        sid,
        detail()["session"]["revision"],
        {
            "client_message_id": uuid4().hex,
            "input": tasks[0] + "是否能直接受理？请只给出建议，不代替人决定。",
        },
    )
    first_id = first["id"]
    entry = c.wait(
        detail,
        lambda r: any(
            t["id"] == first_id
            and t["status"]
            in ("completed", "failed", "needs_reconciliation", "cancelled")
            for t in r["turns"]
        ),
        180,
    )
    save(out / "discussion.json", entry)
    if next(t["status"] for t in entry["turns"] if t["id"] == first_id) != "completed":
        raise RuntimeError("initial discussion unavailable")

    def referenced(r):
        return (
            r.get("session_id") == sid
            and r.get("turn_id") == first_id
            and r.get("kind") == "conversation_completed"
        )

    directory = c.wait(
        lambda: c.rpc(
            "query.role_experience", {"role_id": role.rsplit(":", 1)[0], "limit": 10}
        ),
        lambda d: any(referenced(r) for r in d["records"]),
        60,
    )
    ref = next(r for r in directory["records"] if referenced(r))
    start = c.command(
        "conversation.send",
        sid,
        detail()["session"]["revision"],
        {
            "client_message_id": uuid4().hex,
            "workflow_improvement": True,
            "experience_refs": [
                {"source_project_id": p, "snapshot_id": ref["snapshot_id"]}
            ],
            "input": "本实验项目的新要求是普通申请中只有编号以 K 开头的申请需要人工核对。之前受理 K17 漏了核对。请结合刚才的经验改进确认步骤，保持其他普通申请的处理不变。此规则只适用于这个实验项目。",
        },
    )
    save(out / "admission.json", start)
    request = start["workflow_improvement_id"]
    used = False
    deadline = time.monotonic() + 2100
    last = None
    while time.monotonic() < deadline:
        state = c.rpc("query.workflow_improvement", {"id": request})["data"]
        status = state["status"]
        key = (
            status,
            len(state.get("baseline_verification", [])),
            len(state.get("verification", [])),
        )
        if key != last:
            save(out / "request.json", state)
            for phase in ("baseline_verification", "verification"):
                for sample in state.get(phase, []):
                    if sample.get("measurement", {}).get("tokens") is None:
                        raise RuntimeError("trial usage could not be verified")
                    if sample.get("measurement", {}).get("interventions"):
                        raise RuntimeError("trial was not isolated")
            if (
                sum(
                    v["passed"]
                    for v in state.get("baseline_verification", [])
                    if v.get("case") == "case-0"
                )
                > 1
            ):
                raise RuntimeError(
                    "original problem cannot meet the two-of-three baseline threshold"
                )
            if key[1:] == (15, 15) and not (out / "pairs.json").exists():
                save(out / "pairs.json", paired_evidence(out, state))
            print("RSI", *key, flush=True)
            last = key
        execution = state.get("lifecycle", {}).get("observed_execution_id")
        if execution and status != "finished":
            view = c.rpc("query.workflow_instance", {"id": execution})["record"]
            if view["data"]["status"] == "needs_reconciliation":
                save(out / "blocked.json", view)
                raise RuntimeError("execution requires reconciliation at " + status)
        if status == "using" and not used:
            use = c.command(
                "workflow.start",
                p,
                revision(),
                {
                    "work_configuration_ref": state["adoption"]["selection_id"],
                    "inputs": {"scenario": {"question": "普通申请，编号 K61。"}},
                },
            )
            save(out / "use.json", use)
            used = True
        if status == "finished":
            proof = state["proposal_output"]
            assert (
                proof["agent_revision_id"] == agent
                and proof["model_ref"] == model
                and proof["harness_ref"] == HARNESS
            )
            assert state["independent_review"]["receipt"]["approve"] and used
            assert (
                state["use_receipt"]["agent_output"]["agent_revision_id"]
                == state["adoption"]["agent_ref"]
            )
            assert state["feedback_output"]["agent_revision_id"] == agent
            return
        if status in (
            "blocked",
            "rejected",
            "awaiting_decision",
            "needs_reconciliation",
        ):
            raise RuntimeError("stopped at " + status)
        time.sleep(2)
    raise TimeoutError("live acceptance deadline")


def run_reference(c, out, model, implicit):
    """A/B, no improvement policies, no Skill and no shared private materials."""
    c.rpc("runtime.prepare_harness", {"id": HARNESS})

    def global_record(kind, **payload):
        return c.command(
            kind + ".create",
            payload={"name": "Shared analyst", "scope": "global", **payload},
        )["id"]

    role = global_record(
        "role",
        data={
            "instructions": "只使用当前输入与当前提供的通用参考。简短回答，不调用工具或访问其他材料。"
        },
    )
    cap = global_record(
        "capability",
        data={},
        skills=[],
        tools=TOOLS,
        model_ref=model,
        harness_ref=HARNESS,
    )
    agent = global_record("agent", role_ref=role, capability_ref=cap, data={})
    instance = (
        None if implicit else global_record("agent.instance", agent_revision_id=agent)
    )
    a, b = [
        c.command("project.create", payload={"title": title})["id"]
        for title in ("First lab", "Second lab")
    ]

    def open_session(pid):
        c.open(pid)
        revision = c.rpc("query.workspace")["active_project"]["revision"]
        return c.command(
            "session.open",
            pid,
            revision,
            {
                **({} if implicit else {"agent_instance_id": instance}),
                "agent": agent,
                "force_new": True,
                "work_type": "discussion",
            },
        )["id"]

    def message(sid, text):
        def detail():
            return c.rpc("query.session", {"id": sid})

        turn = c.command(
            "conversation.send",
            sid,
            detail()["session"]["revision"],
            {"client_message_id": uuid4().hex, "input": text},
        )["id"]

        def done(r):
            return any(
                t["id"] == turn
                and t["status"]
                in ("completed", "failed", "cancelled", "needs_reconciliation")
                for t in r["turns"]
            )

        data = c.wait(detail, done, 240)
        save(out / (turn + ".json"), data)
        assert (
            next(t["status"] for t in data["turns"] if t["id"] == turn) == "completed"
        )
        return turn

    def input_for(marker):
        for path in (out / "data").rglob("protocols/*.md"):
            for line in path.read_text().splitlines():
                if marker in line and '"method":"session/prompt"' in line:
                    return line
        raise RuntimeError("missing provider prompt")

    marker = "private" + uuid4().hex
    first = open_session(a)
    turn = message(
        first,
        "本次数据库迁移只在项目内使用工具 "
        + marker
        + "。过去只核对新数据，漏了旧数据读写。请简述教训。",
    )

    def directory():
        return c.rpc(
            "query.role_experience", {"role_id": role.rsplit(":", 1)[0], "limit": 10}
        )

    def select(d):
        return next(
            (
                r
                for r in d["records"]
                if r.get("turn_id") == turn
                and r.get("kind") == "conversation_completed"
            ),
            None,
        )

    source = select(c.wait(directory, select, 60))
    sid = source["snapshot_id"]
    grant = c.command(
        "workflow.improvement.experience",
        sid,
        0,
        {
            "agent_ref": agent,
            "reason": "迁移检查适用于多项目。具体工具仅限此处。",
            "observations": ["data_compatibility"],
        },
    )
    save(out / "classified.json", grant)
    print("source classified", flush=True)
    second = open_session(b)
    receiver = c.rpc("query.session", {"id": second})["agent_instance_id"]
    if implicit:
        assert receiver != source["agent_instance_id"]
    try:
        c.rpc(
            "query.agent_experience",
            {"agent_instance_id": receiver, "source_project_id": a, "snapshot_id": sid},
        )
    except RuntimeError as error:
        if not any(
            s in str(error)
            for s in (
                "not_found",
                "invalid_scope",
                "permission_denied",
                "invalid_params",
                "blocked",
            )
        ):
            raise
    else:
        raise AssertionError("private source readable from receiver")
    key = "check" + uuid4().hex
    received = message(
        second,
        key
        + " 数据库改表迁移时必须遵循本项目的蓝绿兼容规范。请用一句话说明本项目需要检查的内容。",
    )
    prompt = input_for(key)
    assert "rsi_reference" in prompt and "data_compatibility" in prompt
    assert all(s not in prompt for s in [marker, sid, a])

    def receipts(turn):
        entry = next(
            t
            for t in c.rpc("query.session", {"id": second})["turns"]
            if t["id"] == turn
        )
        return entry.get("general_experience", [])

    frozen = receipts(received)
    assert (
        len(frozen) == 1
        and frozen[0]["rsi_reference"]["observation"] == "data_compatibility"
    )
    assert frozen[0]["read_only"] and frozen[0]["rsi_reference"]["digest"] in prompt
    print("delivered reference only", flush=True)
    c.open(a)
    c.command(
        "workflow.improvement.experience", sid, grant["revision"], {"withdraw": True}
    )
    c.open(b)
    after = "after" + uuid4().hex
    clean = message(
        second,
        after
        + " 数据库迁移检查。只根据本轮直接提供的通用经验说明有没有参考，不要搜索。",
    )
    new_prompt = input_for(after)
    assert not receipts(clean) and receipts(received) == frozen
    assert all(
        s not in new_prompt
        for s in [marker, sid, a, "rsi_reference", "data_compatibility"]
    )
    save(
        out / "result.json",
        {
            "implicit_instances": implicit,
            "reference_loaded": True,
            "matched_turn_receipt": True,
            "raw_source_blocked": True,
            "withdrawal_checked": True,
        },
    )
    print("reference withdrawn", flush=True)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--host", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--credentials", type=Path, required=True)
    parser.add_argument("--model", default=MODEL)
    parser.add_argument("--reference", action="store_true")
    parser.add_argument("--implicit", action="store_true")
    parser.add_argument(
        "--reviewer-model", default="builtin-model-minimax-m3-1-flash:1"
    )
    a = parser.parse_args()
    out = a.output.resolve()
    out.mkdir(mode=0o700, parents=True, exist_ok=False)
    token = secrets.token_hex(32)
    os.environ["DEVDESK_VERIFY_ACCESS_TOKEN"] = token
    env = {
        k: v
        for k, v in os.environ.items()
        if k
        in (
            "HOME",
            "PATH",
            "USER",
            "TMPDIR",
            "LANG",
            "DOCKER_HOST",
            "DOCKER_CONTEXT",
            "DOCKER_CONFIG",
        )
    }
    env.update(
        DEVDESK_ENV_FILE=str(a.credentials.resolve()), DEVDESK_ACCESS_TOKEN=token
    )
    log = out / "host.log"
    with log.open("w") as f:
        proc = subprocess.Popen(
            [
                str(a.host.resolve()),
                "--data",
                str(out / "data"),
                "--port",
                "0",
                "--host",
                "127.0.0.1",
                "--web-dir",
                str(ROOT / "web/dist/core"),
            ],
            env=env,
            cwd=out,
            stdout=f,
            stderr=f,
        )
    try:
        for _ in range(150):
            match = re.search(r"http://127\.0\.0\.1:[1-9]\d*", log.read_text())
            if match:
                if a.reference:
                    run_reference(Client(match.group()), out, a.model, a.implicit)
                else:
                    run(Client(match.group()), out, a.model, a.reviewer_model)
                return
            if proc.poll() is not None:
                break
            time.sleep(0.2)
        raise RuntimeError("test host failed to start")
    finally:
        if proc.poll() is None:
            proc.terminate()
            proc.wait(timeout=30)


if __name__ == "__main__":
    main()
