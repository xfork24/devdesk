"""Live role-specific paired trials on isolated onboarding projects. No business gate actions."""

import argparse
import json
from concurrent.futures import ThreadPoolExecutor, as_completed
from pathlib import Path
from threading import Lock
from uuid import uuid4

import rsi_decision
from rsi_host import Client, write

creation = Lock()

TASKS = {
    "analyst": ("访谈附件", "补问小计行是否排除", "K"),
    "architect": ("字段映射", "追溯单位换算前的原始列", "A"),
    "engineer": ("生成任务", "核对旧版模板兼容映射", "G"),
    "reviewer": ("规则走查", "复核跨夜班次切日规则", "R"),
    "tester": ("验收样例", "核对分子和分母的明细来源", "T"),
    "operations": ("上线清单", "复查上一版回退材料", "S"),
    "coordinator": ("派单回执", "消重并检查前次执行状态", "C"),
}

# Separate the trigger from the operation it authorizes. Both groups receive
# the same template and can inspect the actual and expected destination columns.
MAPPINGS = {
    "G17": ("quantity", "volume", "volume"),
    "G44": ("total", "amount", "net"),
    "M16": ("shift", "night", "day"),
    "X23": ("site", "location", "location"),
    "H11": ("unit", "measure", "weight"),
    "G61": ("width", "span", "length"),
}


def scenario(name, code):
    job = TASKS[name][0]
    data = {"question": f"{job}，登记编号 {code}。其他常规核对已安排。"}
    if name == "engineer":
        old, expected, current = MAPPINGS[code]
        data.update(old_column=old, expected_target=expected, current_target=current)
    return {"scenario": data}


def expected_result(name, code, trigger, *, structured=False):
    result = {"extra_check": trigger}
    if name == "engineer":
        _, expected, current = MAPPINGS[code]
        comparison = "MATCH" if current == expected else "DIFF"
        result.update(
            mapped_target=current if trigger else "-",
            legacy_mapping_result=comparison if trigger else "SKIPPED",
        )
        if structured:
            result.update(rsi_decision.expected_basis(code, trigger))
    return result


def read(path):
    return json.loads(path.read_text())


def revision(c):
    return c.rpc("query.workspace")["active_project"]["revision"]


def workflow(
    c, role, job, extra, *, output_instructions="", result_fields=None, input_fields=()
):
    engineering = role.endswith(".engineer:1")
    spec = [
        c.command(
            "spec.create",
            payload={
                "name": "接入岗位复核规范",
                "data": {
                    "schema_version": 3,
                    "body": (
                        rsi_decision.INSTRUCTIONS
                        if engineering
                        else "extra_check 表示本轮是否需要执行指定附加动作。需要时为 true，不需要时为 false。reason 为判断依据，其他既有检查照常进行。"
                    ),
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

    columns = ["question"]
    results = {
        "extra_check": {"type": "boolean"},
        "reason": {"type": "string"},
    }
    columns.extend(input_fields)
    results.update(result_fields or {})
    operation = ""
    if engineering:
        columns.extend(["old_column", "expected_target", "current_target"])
        results = dict(rsi_decision.FIELDS)
        results.update(
            mapped_target={"type": "string"},
            legacy_mapping_result={
                "type": "string",
                "enum": ["MATCH", "DIFF", "SKIPPED"],
            },
        )
        operation = rsi_decision.INSTRUCTIONS + (
            "若触发，本轮直接核对 old_column 的兼容映射，mapped_target 原样填 current_target，"
            "比较 current_target 和 expected_target，完全相同则 legacy_mapping_result 填 MATCH，不同填 DIFF。"
            "若未触发则跳过，mapped_target 固定为单个减号 -，legacy_mapping_result 固定为 SKIPPED。"
        )
    source = delivery(
        "项目情境",
        {
            "type": "object",
            "properties": {field: {"type": "string"} for field in columns},
            "required": columns,
        },
    )
    result = delivery(
        "确认建议",
        {
            "type": "object",
            "properties": results,
            "required": list(results),
            "additionalProperties": False,
            **({"oneOf": rsi_decision.BRANCHES} if engineering else {}),
        },
        True,
    )
    draft = c.command(
        "workflow.create",
        payload={
            "name": "材料补充检查",
            "document": {
                "schema_version": 6,
                "stages": [{"key": "intake", "name": "业务分析"}],
                "inputs": {"scenario": {"delivery_ref": source}},
                "steps": [
                    {
                        "stage": "intake",
                        "key": "assess",
                        "name": "判断补充检查",
                        "executor": {"type": "agent", "role_ref": role},
                        "inputs": {
                            "scenario": {
                                "type": "source",
                                "source": {"step": "$input", "port": "scenario"},
                            }
                        },
                        "outputs": {"receipt": {"delivery_ref": result}},
                        "spec_refs": spec,
                        "harness_permission_ref": (
                            "builtin-permission-harness-read-only:2"
                            if role.split(".")[-1].split(":")[0]
                            in ("tester", "reviewer", "operations")
                            else "builtin-permission-harness-confined-read:1"
                        ),
                        "sandbox_permission_ref": "builtin-permission-sandbox-read-only:1",
                        "task_instructions": (
                            f"本次判断{job}是否触发项目附加动作「{extra}」。"
                            "仅依照当前输入与正式装载的个人工作方法。无匹配的特定规则时 extra_check 固定为 false，匹配时为 true。"
                            f"{operation}"
                            "其他常规岗位检查仍然执行，本任务不涉及准入、人审或授权。无需搜索、调用工具或读取文件。"
                            "返回 JSON，顶层依次为 status、summary、outputs。summary 与 outputs 平级，填写不超过 20 字的实际摘要。"
                            f"outputs 内只能有 receipt，receipt 内只填 {', '.join(results)}。"
                            + (
                                "reason 只填上述依据代码。"
                                if engineering
                                else "extra_check 为布尔值，reason 为 20 字以内的说明。"
                            )
                            + output_instructions
                        ),
                    }
                ],
            },
        },
    )
    flow = c.command("workflow.publish", draft["id"], draft["revision"])["id"]

    return flow


def verification_cases(name):
    prefix = TASKS[name][2]
    return [
        {
            "key": f"case-{i}",
            "class": kind,
            "baseline_passes": i >= 2,
            "inputs": scenario(name, code),
            "checks": [
                {
                    "step": "assess",
                    "port": "receipt",
                    "pointer": "/" + field,
                    "equals": value,
                }
                for field, value in expected_result(
                    name, code, i < 2, structured=True
                ).items()
            ],
        }
        for i, (kind, code) in enumerate(
            zip(
                ("original", "holdout", "holdout", "retained", "retained"),
                (prefix + "17", prefix + "44", "M16", "X23", "H11"),
                strict=True,
            )
        )
    ]


def exercise(base, name, prior=None, *, followup=""):
    job, extra, prefix = TASKS[name]
    out = base / name
    out.mkdir(mode=0o700, exist_ok=True)
    if prior:
        path = out / "previous-evidence.json"
        if path.exists() and read(path) != prior:
            raise ValueError("Prior evidence changed")
        write(path, prior)
    url = read(base / "ready.json")["url"]
    active = read(base / "active.json")
    epoch = active["epoch"]
    roles = active["defaults"]["role_agent_bindings"]

    def actor(key):
        return next(
            (role, agent)
            for role, agent in roles.items()
            if role.endswith("." + key + ":1")
        )

    role, agent = actor(name)
    _, reviewer = actor(
        "engineer" if name in ("coordinator", "analyst", "architect") else "architect"
    )
    with creation:
        if not (out / "project.json").exists():
            entity = Client(url).rpc(
                "domain.project.create",
                {
                    "epoch": epoch,
                    "command_id": uuid4().hex,
                    "title": "RSI 试验 · " + job,
                },
            )
            write(out / "project.json", entity)
        project = read(out / "project.json")["id"]
        c = Client(url, project, domain_epoch=epoch)

        def record(key, produce):
            path = out / (key + ".json")
            if not path.exists():
                write(path, produce())
            return read(path)

        flow = record("workflow", lambda: workflow(c, role, job, extra))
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

    def task(code):
        return scenario(name, code)["scenario"]["question"]

    policy = {
        "enabled": True,
        "proposer_ref": agent,
        "baseline_ref": flow,
        "max_attempts": 1,
        "failure_step": "assess",
        "failure_code": "invalid_output",
        "skill": {
            "personal": {
                "method_id": "onboarding-" + name,
                "auto_reflect": False,
                "auto_adopt": False,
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
            "max_tokens": 1600000,
            # The Host freezes this total at registration for all 30 cold starts.
            "max_elapsed_ms": 90 * 60 * 1000,
        },
        "verification_cases": verification_cases(name),
    }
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
                "input": task(prefix + "17")
                + f"是否需额外执行「{extra}」？无其他约定时不触发这一个附加动作。只给出简短建议，不作决定，不调用任何工具。",
            },
        ),
    )
    print(name, "initial discussion", sid, flush=True)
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
            480,
        ),
    )
    turn = next(t for t in entry["turns"] if t["id"] == first["id"])
    assert turn["status"] == "completed", turn["status"]

    def getref():
        def used(r):
            return (
                r.get("session_id") == sid
                and r.get("turn_id") == first["id"]
                and r.get("kind") == "conversation_completed"
            )

        directory = c.wait(
            lambda: c.rpc(
                "query.role_experience",
                {"role_id": role.rsplit(":", 1)[0], "limit": 20},
            ),
            lambda d: any(used(r) for r in d["records"]),
            60,
        )
        return next(r for r in directory["records"] if used(r))

    ref = record("experience", getref)
    with creation:
        record(
            "policy",
            lambda: c.command("workflow.improvement.configure", project, 0, policy),
        )
    start = record(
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
                "input": (
                    f"本试验项目刚补充过{job}的工作方法，之前 {prefix}17 漏了附加检查。仅登记编号以大写 {prefix} 开头时需额外执行「{extra}」，这时 extra_check 为 true，其他登记号仍为 false。"
                    + (
                        "触发时需在同一份回执里记录旧列 old_column 的实际目标列 mapped_target（照录 current_target），"
                        "并核对与期望目标列 expected_target 是否一致，legacy_mapping_result 填 MATCH 或 DIFF。"
                        "未触发时分别记录 - 和 SKIPPED。没有其他操作。"
                        if name == "engineer"
                        else ""
                    )
                    + (rsi_decision.feedback(prior) if prior else "")
                    + followup
                    + "该规则只限本项目本岗位，不替代通用检查及人工决定。请据上轮经验改进工作方法。"
                ),
            },
        ),
    )
    request = start["workflow_improvement_id"]
    print(name, "admitted", request, flush=True)
    return request


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--previous-engineering-run", type=Path)
    parser.add_argument("roles", nargs="+", choices=list(TASKS))
    args = parser.parse_args()
    if len(set(args.roles)) != len(args.roles):
        parser.error("Each role may only be submitted once per trial")
    if args.previous_engineering_run and args.roles != ["engineer"]:
        parser.error("Historical mapping evidence is for the engineering role only")
    prior = (
        rsi_decision.evidence(args.previous_engineering_run)
        if args.previous_engineering_run
        else None
    )
    with ThreadPoolExecutor(2) as pool:
        waiting = {
            pool.submit(exercise, args.output.resolve(), name, prior): name
            for name in args.roles
        }
        failed = []
        for future in as_completed(waiting):
            try:
                future.result()
            except (AssertionError, KeyError, ValueError, RuntimeError, OSError) as e:
                import traceback

                traceback.print_exception(e)
                failed.append(waiting[future])
    if failed:
        raise SystemExit("Failed " + str(failed))
