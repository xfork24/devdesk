"""Targeted J2 probe. Real H1, software Feature intake and a changed formula.

Use engineering_host.py --output target/domain-onboarding/change-live. Run this
probe in stages. Check each pending H1 and question before passing its exact ID.
"""

import argparse
import base64
import hashlib
import json
import os
import sqlite3
import subprocess
import sys
from uuid import uuid4

import engineering_trial as trial
from engineering_trial import ENTRY, ROOT, delegation, load, write

BASE = ROOT / "target/domain-onboarding/change-live"
DOMAIN = "change-source"
SDK = ROOT / "sdk/domain"
NEW = "按业务变更将工程量除以工时改为工时除以工程量，单位 h/m3，四舍五入两位。零工程量整批拒绝。工程量大于零且零工时时允许计算为 0.00。原例 12/30=0.40。"
OLD = "按工程量除以工时计算工效，单位 m3/h，四舍五入两位。零工时整批拒绝。原例 30/12=2.50。"
EXAMPLE = ROOT / "target/domain-onboarding/samples/public/口径示例.png"
DELIVERABLES = "提交施工日报 SDK 领域包完整工程、网页说明及测试，Host 在仓库根目录从合入提交构建并回报 ZIP。"


def package(folder):
    """Extend only the synthetic sender. H1 and its manifest are made by the Host."""
    case = {"destination": "string", "proposal": "object"}
    summary = {
        "complete": "boolean",
        "open": "array",
        "coverage": "array",
        "revision": "integer",
        "data": "object",
    }
    receipt = {"status": "string", "digest": "string", "delegation_id": "string"}
    role = (
        "你是建筑日报业务分析师。核对现行口径后交付供业务方逐项确认。"
        "初次按用户给出的 proposal 原样传递至 data，不添加内部字段，revision 取 1。"
        "若发生了实际退回，使用本次退回说明的最新用户决定修改 data 内口径、算例和验收标准，"
        "保持目标和业务范围，并将 revision 与 data.request_revision 同步递增。"
        "请在 coverage 写明本次计算、单位、异常规则和算例。之前的待补截图仅用作事实依据，"
        "由工程团队后续核对。确认规则完整时 complete 为 true 且 open 为空数组。"
    )
    model = {
        "schema_version": 1,
        "domain": {
            "id": DOMAIN,
            "name": "业务口径变更专项",
            "version": "1.0.0",
            "revision": 1,
        },
        "entry": {"workflow": "serve", "mode": "rust"},
        "roles": {"analyst": role},
        "role_profiles": {"analyst": {"profile": "lead"}},
        "bindings": {"offer": "builtin-tool-workflow-delegation-offer:1"},
        "entities": {
            "case": {
                "name": "业务事项",
                "fields": case,
                "workflows": {"serve": "request"},
            }
        },
        "deliveries": {
            "brief": {"name": "原始需求", "fields": case, "acceptance": "原样输入。"},
            "requirements": {"name": "需求确认", "fields": summary, "acceptance": role},
            "receipt": {
                "name": "委托凭证",
                "fields": receipt,
                "producedBy": "offer",
                "acceptance": "使用正式委托工具的真实回执。",
            },
        },
        "workflows": {
            "serve": {
                "name": "变更追问",
                "inputs": {"request": "brief"},
                "result": "issue",
                "steps": [
                    {
                        "id": "requirements",
                        "name": "分析计算口径",
                        "role": "analyst",
                        "output": "requirements",
                        "approval": "human",
                        "arguments": {"brief": {"input": "request"}},
                        "timeout": 900,
                    },
                    {
                        "id": "issue",
                        "name": "委托软件团队",
                        "after": ["requirements"],
                        "operation": "offer",
                        "output": "receipt",
                        "arguments": {
                            "destination": {
                                "input": "request",
                                "pointer": "/destination",
                            },
                            "entry": {"literal": ENTRY},
                            "data": {"step": "requirements", "pointer": "/data"},
                            "revision": {
                                "step": "requirements",
                                "pointer": "/revision",
                            },
                            "request_key": {"literal": "construction-ratio"},
                        },
                    },
                ],
            }
        },
    }
    folder.mkdir(parents=True, exist_ok=True)
    write(folder / "source.json", model)

    def cli(*args):
        subprocess.run(
            ["node", SDK / "cli/devdesk-domain.mjs", *args],
            cwd=folder,
            env={
                "PATH": os.environ["PATH"],
                "HOME": str(folder),
                "DEVDESK_PYTHON": sys.executable,
            },
            check=True,
        )

    cli("compile-model", "source.json", "--out", DOMAIN)
    workflow = folder / DOMAIN / "catalog/workflow/serve-v1.json"
    raw = load(workflow)
    sign, offer = raw["data"]["steps"]
    sign["tags"] = ["required-decision:requirements"]
    sign["allow_completion_override"] = False
    # A tool's projected arguments alone do not prove review of all signed fields.
    offer["inputs"] = {
        "approved": {
            "type": "source",
            "source": {"step": "requirements", "port": "result", "pointer": ""},
        }
    }
    write(workflow, raw)
    cli("build", DOMAIN, "--out", "source.zip")
    return base64.b64encode((folder / "source.zip").read_bytes()).decode()


def configure(client):
    if not (BASE / "saved.json").exists():
        trial.setup(client)
        assert (BASE / "saved.json").exists(), (
            "Wait for repository initialization, then retry setup."
        )
    target = load(trial.TARGET)
    if not (BASE / "source.json").exists():
        archive = BASE / "sender/source.zip"
        if not archive.exists():
            package(archive.parent)
        if not client.call("query.domain.active", domain_id=DOMAIN).get("active"):
            delegation.install(
                client, DOMAIN, base64.b64encode(archive.read_bytes()).decode()
            )
        source = delegation.project(client, DOMAIN)
        write(BASE / "source.json", source)
    source = load(BASE / "source.json")
    if not (BASE / "entry.json").exists():
        entry = {
            "name": ENTRY,
            "sources": [source["project_id"]],
            "automatic": True,
            "origin_field": "origin",
            "result_ports": ["result"],
            "type_ref": "software-development.feature:1",
            "workflow_ref": load(BASE / "saved.json")["data"]["workflow_ref"],
        }
        write(
            BASE / "entry.json",
            client.call(
                "workflow.delegation.publish",
                **target,
                entry=entry,
                expected_revision=0,
                command_id=uuid4().hex,
            ),
        )
    print("Isolated target ready", target["project_id"])


def start(client):
    source = load(BASE / "source.json")
    target = load(trial.TARGET)
    assert not (BASE / "case.json").exists()
    owner = {
        "epoch": source["domain_epoch"],
        "project_id": source["project_id"],
        "entity_id": str(uuid4()),
    }
    proposal = {
        "title": "施工日报工效展示",
        "initial_requirement": "在现有施工日报网页增加展示工效公式的说明，与数据来源图一致。"
        + OLD,
        "request_revision": 1,
        "scope": "只需给现有报表加一条说明，保留上传和下载入口。原始现场口径图由来源方保管，团队不能自行重画。",
        "constraints": "软件团队分析需求时必须先向委托方索取现场标注工程量和工时数据来源的说明图。当前未给出该图，不能假设已经具备。请用 needs_input 向需求方追问。补件出现新的口径冲突时必须另提一次明确的问题，不得替用户裁决。",
        "acceptance": "按原算例核对说明图和工效结果。" + OLD,
        "deliverables": DELIVERABLES,
        "target_branch": "main",
        "implementation_context": {"package_path": "."},
        "materials": [],
    }
    args = {"destination": target["project_id"], "proposal": proposal}
    row = client.call(
        "domain.entity.put",
        **owner,
        type_ref=DOMAIN + ".case:1",
        command_id=uuid4().hex,
        expected_revision=0,
        data=args,
    )
    run = client.call(
        "domain.workflow.start",
        **owner,
        expected_revision=row["revision"],
        command_id=uuid4().hex,
    )
    write(
        BASE / "case.json", {"root": run["execution_id"], "owner": owner, "data": args}
    )
    print("Started signed change trial", run["execution_id"])


def observe(client):
    source = load(BASE / "source.json")
    root = load(BASE / "case.json")["root"]
    target = load(trial.TARGET)

    def view(scope, key):
        return client.call("query.workflow_instance", **scope, id=key)

    src = view(source, root)
    current = src["runtime"]
    sign = next(x for x in current["steps"] if x["step"] == "requirements")
    print(
        "Source",
        current["status"],
        [(x["step"], x["status"], x.get("reason", "")[:120]) for x in current["steps"]],
    )
    if sign["status"] == "waiting_confirmation":
        from client import Client
        from verify_project_regression import read_output

        cl = Client(
            client.origin,
            project=source["project_id"],
            domain_epoch=source["domain_epoch"],
        )
        result = read_output(cl, root, sign["outputs"]["result"])
        assert (
            result["execution_id"] == sign["id"]
            and result["input_digest"] == sign["input_digest"]
        )
        write(BASE / (sign["outputs"]["result"] + ".json"), result)
        confirmed = BASE / (
            "sign-" + str(result["value"]["revision"]) + "-decision.json"
        )
        if (
            not confirmed.exists()
            or load(confirmed)["output"] != sign["outputs"]["result"]
        ):
            print("H1 pending", sign["outputs"]["result"], result["value"])
    tickets = client.call("query.workflow_delegation", **source, root=root)["items"]
    tickets.sort(key=lambda item: item["value"]["request"]["revision"])
    for ticket in tickets:
        r = ticket["value"]
        version = r["request"]["revision"]
        signed = load(BASE / f"sign-{version}.json")
        assert r["source_basis"]["output_id"] == signed["payload"]["outputs"]["result"]
        approved = load(BASE / f"sign-{version}-decision.json")
        assert (
            approved["signed"] and approved["output"] == r["source_basis"]["output_id"]
        )
        assert approved["confirmation_id"] == r["source_basis"]["confirmation_id"]
        assert (
            r["request"]["entry"] == ENTRY
            and r["request"]["request_key"] == "construction-ratio"
        )
        assert r["request"]["destination"] == target["project_id"]
        print("Delegation", version, r["id"], r["status"], r.get("diagnostic"))
        if r.get("target_root"):
            try:
                dest = view(target, r["target_root"])
            except RuntimeError as fault:
                if (
                    fault.args[0]["data"]["code"] != "not_found"
                    or r["status"] != "running"
                ):
                    raise
                manager = client.call(
                    "query.orchestration", **target, owner_id=r["target_owner"]
                )["record"]["data"]
                assert manager["planning_instance_id"] == r["target_root"]
                assert manager["project_id"] == target["project_id"]
                assert manager["owner_id"] == r["target_owner"]
                assert manager["status"] == "active" and not manager["root_instance_id"]
                write(BASE / f"planning-{version}.json", manager)
                print("Planning", manager["planning_instance_id"])
                continue
            assert dest["runtime"]["owner_id"] == r["target_owner"]
            write(BASE / f"target-view-{version}.json", dest)
            print(
                "Target",
                dest["runtime"]["status"],
                [
                    (x["step"], x["status"])
                    for x in dest["runtime"]["steps"]
                    if x["status"] != "queued"
                ],
            )
        if r["status"] == "waiting_input":
            q = r["question"]
            print("Question", q)
            fp = BASE / ("question-" + q["id"] + ".json")
            if not fp.exists():
                write(
                    fp,
                    {
                        "question": q,
                        "root": r["target_root"],
                        "pid": load(trial.HOST / "ready.json")["pid"],
                    },
                )
    write(BASE / "source-view.json", src)
    write(BASE / "tickets.json", tickets)
    return src, sign, tickets


def rejected(fn):
    try:
        fn()
    except RuntimeError as error:
        msg = str(error)[:300]
        print("Rejected", msg)
        return msg
    raise AssertionError("Outdated or ambiguous request accepted")


def actor_proof(client, scope, run, step=None):
    """Retain actual model and turn IDs without recording credentials or prompts."""
    if step:
        sid = step["session_id"]
        agent = step["agent_revision_id"]
    else:
        ctl = client.call("query.orchestration", **scope, root_instance_id=run)
        manager = ctl["record"]["data"]
        sid, agent = manager["session_id"], manager["agent_revision_id"]
    view = client.call("query.session", **scope, id=sid, limit=12)
    binding = view["current_runtime_binding"]["agent_configuration"]
    assert binding["agent_revision_id"] == agent
    assert binding["model_revision_id"] == "builtin-model-gpt-6-2-sol-high:1"
    assert binding["harness_revision_id"] == "builtin-harness-codex-managed:2"
    return {
        "root": run,
        "agent": agent,
        "session": sid,
        "model": binding["model_revision_id"],
        "harness": binding["harness_revision_id"],
        "turns": [{"id": row["id"], "status": row["status"]} for row in view["turns"]],
    }


def check_supplement(client, old, stage, evidence):
    """Bind the original screenshot to the exact resumed Analyst's read receipt."""
    from engineering_evidence import value_digest
    from export_evidence import read_payload

    target = load(trial.TARGET)
    (reference,) = evidence["args"]["materials"]
    assert reference["sha256"] == hashlib.sha256(EXAMPLE.read_bytes()).hexdigest()
    assert old["last_answer"]["materials"] == [reference]
    assert old["last_answer"]["question_id"] == evidence["args"]["question_id"]
    assert stage["session_id"] == evidence["session"]
    folder = trial.HOST / "data/software-development/projects" / target["project_id"]
    database = folder / "project.sqlite3"
    assert database.resolve().is_relative_to(BASE.resolve())
    calls = []
    with sqlite3.connect(database.as_uri() + "?mode=ro", uri=True) as db:
        rows = db.execute(
            """SELECT id,data FROM governance_records
               WHERE type='platform_call' AND json_extract(data,'$.handler')='material.process'
                 AND json_extract(data,'$.status')='succeeded'
                 AND json_extract(data,'$.request.caller.session_id')=?
                 AND json_extract(data,'$.request.caller.execution_id')=?
                 AND json_extract(data,'$.request.caller.turn_id')=?""",
            (stage["session_id"], stage["id"], stage["turn_id"]),
        )
        for call, raw in rows:
            row = json.loads(raw)
            args = row["request"]["arguments"]
            if args["operation"] != "inspect":
                continue
            for ref in args["materials"]:
                if ref.get("sha256") != reference["sha256"]:
                    continue
                local = client.call(
                    "material.describe", **target, material_id=ref["material_id"]
                )
                assert local["project_id"] == target["project_id"]
                assert local["sha256"] == reference["sha256"]
                with client.request(
                    "/materials/content", {**target, "reference": local}
                ) as response:
                    assert response.read() == EXAMPLE.read_bytes()
                receipt = read_payload(db, db, folder, row["receipt"])
                assert row["receipt_digest"] == value_digest(receipt)
                calls.append(
                    {
                        "id": call,
                        "caller": row["request"]["caller"],
                        "ref": local,
                        "digest": row["receipt_digest"],
                        "receipt": receipt,
                    }
                )
    write(BASE / "supplement-reads.json", calls)
    assert calls, "The waiting Analyst did not inspect the supplied image"


def clarify(client, sign, src, expected):
    """Keep the source image for the software team's own evidence check."""
    assert sign["status"] == "waiting_input" and sign["turn_id"] == expected
    scope_question = "SDK" in sign["reason"] and "范围" in sign["reason"]
    assert scope_question or ("图" in sign["reason"] and "工程量" in sign["reason"])
    source = load(BASE / "source.json")
    runtime = src["runtime"]
    payload = {
        "execution_id": sign["id"],
        "step": sign["step"],
        "plan_revision_id": runtime["active_plan_revision_id"],
        "expected_step_revision": src["step_revisions"][sign["id"]],
        "control_version": runtime["control_version"],
        "input": (
            (
                "业务变动仅限在现有日报加一条工效公式说明，保留上传下载。SDK 完整工程已经存在。"
                "我们确认按项目标准交付完整的原工程及本次改动、网页说明与测试，由 Host 从合入提交构建 ZIP。"
                "这里只是补齐交付载体，未要求重做整个工程，也没有扩大业务范围。请在原 proposal 中补一项 deliverables，原文为「"
                + DELIVERABLES
                + "」。"
                if scope_question
                else ""
            )
            + "现场负责人确认，工程量来自工程量表各明细合计，工时来自人工工时表各明细合计。"
            "施工日报原签口径为 30/12=2.50 m3/h，零工时整批拒绝。"
            "现场图仅是既有口径的印证，约定由软件团队接单后向我索取原件核实。"
            "请勿在本次签署前代收、重画或假称已核实图，也不把工程团队的收图任务当作未决业务口径。"
            "本次交付保留原 proposal 和图片后交的约定，coverage 写明分工及数据来源。"
        ),
        "reason": "确认口径和交接安排",
    }
    result = client.call(
        "workflow.step.input",
        **source,
        target=load(BASE / "case.json")["root"],
        command_id=uuid4().hex,
        expected_revision=src["record"]["revision"],
        payload=payload,
    )
    write(
        BASE / ("clarify-" + expected + ".json"),
        {"question": sign, "payload": payload, "result": result},
    )


def signoff(client, sign, src, prior, expected):
    case = load(BASE / "case.json")
    scope = load(BASE / "source.json")
    assert (
        sign["status"] == "waiting_confirmation"
        and sign["outputs"]["result"] == expected
    )
    raw = load(BASE / (expected + ".json"))["value"]

    def decision():
        release = client.call("query.workflow_release", **scope, root=case["root"])
        return next(
            row for row in release["decisions"] if row["kind"] == "requirements"
        )

    offered = decision()
    assert not offered["signed"] and not offered["withdrawn"]
    assert offered["execution_id"] == sign["id"]
    assert offered["output"] == expected and offered["data"] == raw
    assert raw["complete"] is True and raw["open"] == [] and raw["coverage"]
    version = len(prior) + 1
    assert (
        version in (1, 2)
        and raw["revision"] == raw["data"]["request_revision"] == version
    )
    assert raw["data"]["target_branch"] == "main"
    if version == 1:
        assert raw["data"] == {**case["data"]["proposal"], "deliverables": DELIVERABLES}
    else:
        assert prior[0]["value"]["status"] == "cancelled"
        assert raw["data"]["deliverables"] == DELIVERABLES
        assert (
            raw["data"]["materials"]
            == load(BASE / "supplement.json")["args"]["materials"]
        )
        for field in ("title", "scope", "implementation_context"):
            assert raw["data"][field] == case["data"]["proposal"][field]
        assert all(
            "0.40" in raw["data"][key] and "h/m3" in raw["data"][key]
            for key in ("initial_requirement", "acceptance")
        )
        assert expected != prior[0]["value"]["source_basis"]["output_id"]
    args = dict(
        **scope,
        command_id=uuid4().hex,
        target=case["root"],
        expected_revision=src["record"]["revision"],
        payload={
            "step": "requirements",
            "execution_id": sign["id"],
            "input_digest": sign["input_digest"],
            "outputs": sign["outputs"],
            "accept_result": offered["accept_result"],
            "reason": "经逐项核对隔离工程试验原件，依授权代办本次需求确认。"
            + (OLD if version == 1 else NEW),
        },
    )
    if version == 2:
        old = load(BASE / "sign-1.json")["payload"]
        failure = rejected(
            lambda: client.call(
                "workflow.step.confirm",
                **{**args, "command_id": uuid4().hex, "payload": old},
            )
        )
        write(BASE / "stale-signature.json", {"payload": old, "rejected": failure})
    elif (BASE / "rejected-sign-1.json").is_file():
        original = load(BASE / "rejected-sign-1.json")["payload"]
        rejected(
            lambda: client.call(
                "workflow.step.confirm",
                **{**args, "command_id": uuid4().hex, "payload": original},
            )
        )
    result = client.call("workflow.step.confirm", **args)
    write(BASE / f"sign-{version}.json", args)
    approved = decision()
    write(BASE / f"sign-{version}-decision.json", approved)
    assert approved["signed"] and approved["data"] == raw
    assert result == client.call("workflow.step.confirm", **args)
    print("Confirmed", version, expected)


def answer(client, tickets, expected, change, *, supplement_text=None):
    source = load(BASE / "source.json")
    (ticket,) = tickets
    old = ticket["value"]
    q = old["question"]
    assert old["status"] == "waiting_input" and q["id"] == expected
    retained = load(BASE / ("question-" + expected + ".json"))
    assert retained["root"] == old["target_root"] and retained["question"] == q
    assert (
        q["instance"] == old["target_root"] and q["binding"]["step"] == "requirements"
    )
    target = load(BASE / "target-view-1.json")["runtime"]
    stage = next(
        step for step in target["steps"] if step["id"] == q["binding"]["execution_id"]
    )
    assert stage["status"] == "waiting_input" and stage["turn_id"] == q["turn_id"]
    assert "gpt-6-2-sol-analyst" in stage["agent_revision_id"]
    target_scope = load(trial.TARGET)
    assignee = actor_proof(client, target_scope, old["target_root"], stage)
    assert any(row["id"] == stage["turn_id"] for row in assignee["turns"])
    source_step = next(
        s
        for s in load(BASE / "source-view.json")["runtime"]["steps"]
        if s["step"] == "requirements"
    )
    write(
        BASE / ("actors-" + expected + ".json"),
        {
            "source_manager": actor_proof(client, source, old["root"]),
            "source_analyst": actor_proof(client, source, old["root"], source_step),
            "target_manager": actor_proof(client, target_scope, old["target_root"]),
            "target_analyst": assignee,
        },
    )
    if change:
        evidence = load(BASE / "supplement.json")
        assert q["id"] != evidence["args"]["question_id"]
        assert (
            evidence["execution"] == stage["id"]
            and evidence["turn"] != stage["turn_id"]
        )
        check_supplement(client, old, stage, evidence)
        text = NEW
        intent = "change_requirements"
        refs = []
    else:
        assert retained["pid"] != load(trial.HOST / "ready.json")["pid"], (
            "Restart while the original question is pending"
        )
        refs = [
            trial.upload(
                client, source, trial.material(EXAMPLE.name, EXAMPLE.read_bytes())
            )
        ]
        intent = "supplement"
        text = (
            supplement_text
            or "仅补已有来源。图中 A 来自工程量明细，B 来自人工工时明细。请实际读取这份图，核对两组明细如何相加，保留原两位小数，不改变任何已签规则。现场另有未确认提议，可能改用工时除以工程量。该提议与图及现行要求冲突，请在开发前单独询问需求方本次最终采用哪个口径。"
        )
    args = dict(
        **source,
        delegation_id=old["id"],
        expected_revision=ticket["revision"],
        command_id=uuid4().hex,
        question_id=expected,
        input=text,
        materials=refs,
    )
    invalid = rejected(lambda: client.call("workflow.delegation.answer", **args))
    assert "补充事实" in invalid
    args.update(command_id=uuid4().hex, intent=intent)
    first = client.call("workflow.delegation.answer", **args)
    again = client.call("workflow.delegation.answer", **args)
    assert first["value"]["operator_command"] == again["value"]["operator_command"]
    if change:
        assert first["value"]["status"] == "cancelling"
        assert (
            first["value"]["change_request"]["input"] == NEW
            and first["value"]["answer"] is None
        )
    write(
        BASE / (intent + ".json"),
        {
            "args": args,
            "execution": stage["id"],
            "turn": stage["turn_id"],
            "session": stage["session_id"],
            "rejected": invalid,
            "result": first,
            "replay": again,
        },
    )
    print("Recorded", intent, old["id"], q["id"])


def obsolete(client, ticket):
    source = load(BASE / "source.json")
    old = ticket["value"]
    assert old["status"] == "cancelled" and old["change_request"]["input"] == NEW
    assert load(BASE / "target-view-1.json")["runtime"]["status"] == "cancelled"
    assert not old.get("accepted")
    # A cancellation can retain the last observed request for input. Use that
    # exact report digest to ensure a real historical receipt is not adoptable.
    assert old["report"]["status"] != "completed" and not old["report"].get("outputs")
    assert old["report_digest"]
    args = dict(**source, delegation_id=old["id"], expected_revision=ticket["revision"])
    reject_review = rejected(
        lambda: client.call(
            "workflow.delegation.review",
            **args,
            command_id=uuid4().hex,
            report_digest=old["report_digest"],
        )
    )
    reject_reopen = rejected(
        lambda: client.call(
            "workflow.delegation.resume",
            **args,
            command_id=uuid4().hex,
            reason="隔离负例，不能重开因业务需求变更而取消的旧工作",
        )
    )
    assert "不允许签收" in reject_review and "只能续接" in reject_reopen
    return {"review": reject_review, "resume": reject_reopen}


def rework(client, src, sign, tickets, expected, correct=False):
    (ticket,) = tickets
    old = ticket["value"]
    assert old["id"] == expected
    refusals = obsolete(client, ticket)
    if correct:
        assert sign["status"] == "waiting_confirmation"
        current = load(BASE / (sign["outputs"]["result"] + ".json"))["value"]
        assert current["revision"] == 2 and not current["data"]["materials"]
    else:
        assert sign["outputs"]["result"] == old["source_basis"]["output_id"]
    source = load(BASE / "source.json")
    runtime = src["runtime"]
    refs = load(BASE / "supplement.json")["args"]["materials"]
    assert len(refs) == 1 and refs[0]["project_id"] == source["project_id"]
    assert refs[0]["sha256"] == hashlib.sha256(EXAMPLE.read_bytes()).hexdigest()
    reason = (
        "施工日报已签口径变更。请保留相同项目、相同需求和目标路径，重新交付 H1。"
        + old["change_request"]["input"]
        + " 修改 initial_requirement 与 acceptance，均写明 12/30=0.40 h/m3，调整已收到来源图后的说明。图仅佐证两组明细的来源，图上算法已作废。data.request_revision 与 revision 都取 2，当前材料补正不再增加修订号。"
        + " 逐字保留上一版 data.deliverables 的交付要求。"
        + DELIVERABLES
        + " 原委托已经取消，新委托需独立授权。不得留空，请将本来源项目已上传的现场图原始引用数组逐字放入 data.materials。"
        + json.dumps(refs, ensure_ascii=False)
    )
    args = dict(
        **source,
        target=old["root"],
        expected_revision=src["record"]["revision"],
        command_id=uuid4().hex,
        payload={
            "execution_id": sign["id"],
            "step": "requirements",
            "plan_revision_id": runtime["active_plan_revision_id"],
            "expected_step_revision": src["step_revisions"][sign["id"]],
            "control_version": runtime["control_version"],
            "reason": reason,
        },
    )
    receipt = client.call("workflow.step.rework", **args)
    write(
        BASE / ("rework-attachment.json" if correct else "rework.json"),
        {"rejected": refusals, "command": args, "receipt": receipt},
    )
    print("Analyst reassessment requested", old["id"])


def verify(client, tickets, expected):
    old_row, _ = tickets
    old, new = [r["value"] for r in tickets]
    assert new["id"] == expected and new["status"] in ("running", "waiting_input")
    assert new["source"] == old["source"] and new["root"] == old["root"]
    for k in ("request_key", "destination", "entry"):
        assert new["request"][k] == old["request"][k]
    for k in ("confirmation_id", "output_id", "digest"):
        assert (
            new["source_basis"][k] and new["source_basis"][k] != old["source_basis"][k]
        )
    assert (
        old["request"]["revision"] == 1
        and new["request"]["revision"]
        == new["request"]["data"]["request_revision"]
        == 2
    )
    assert (
        new["target_root"] != old["target_root"]
        and new["target_owner"] != old["target_owner"]
    )
    active = load(BASE / "target-view-2.json")
    current = active["runtime"]
    assert current["owner_id"] == new["target_owner"]
    assert current["status"] in ("running", "waiting_input", "blocked")
    assert active["record"]["id"] == new["target_root"]
    assert any(
        s["step"] == "requirements" and s["session_id"] and s["status"] != "queued"
        for s in current["steps"]
    )
    write(BASE / "target-view-2-running.json", active)
    assert "0.40" in new["request"]["data"]["initial_requirement"]
    failures = obsolete(client, old_row)
    target = load(trial.TARGET)
    view = client.call(
        "query.domain.entities",
        epoch=target["domain_epoch"],
        project_id=target["project_id"],
        types=["software-development.feature:1"],
    )
    for r in (old, new):
        feature = next(
            e["data"] for e in view["records"] if e["id"] == r["target_owner"]
        )
        assert feature["origin"]["delegation_id"] == r["id"]
        assert feature["origin"]["source_project"] == r["source"]
        assert feature["origin"]["requirement_digest"] == r["digest"]
        assert feature["request_revision"] == r["request"]["revision"]
        if r is old:
            assert not feature["materials"]
        else:
            (received,) = feature["materials"]
            (original,) = load(BASE / "supplement.json")["args"]["materials"]
            assert new["request"]["data"]["materials"] == [original]
            assert received["project_id"] == target["project_id"]
            assert received["material_id"] not in {
                original["material_id"],
                load(BASE / "supplement-reads.json")[0]["ref"]["material_id"],
            }
            assert received["sha256"] == original["sha256"]
            assert received == client.call(
                "material.describe", **target, material_id=received["material_id"]
            )
            with client.request(
                "/materials/content", {**target, "reference": received}
            ) as response:
                assert response.read() == EXAMPLE.read_bytes()
    body = {"old": old, "new": new, "new_copy": received, "rejected": failures}
    write(BASE / "change-proof.json", body)
    print("Replacement verified", old["target_root"], new["target_root"])


def stop_sender(client, src, tickets, expected):
    """End the short probe only after both recipient roots have stopped."""
    proof = load(BASE / "change-proof.json")
    case = load(BASE / "case.json")
    assert case["root"] == expected == proof["new"]["root"]
    assert len(tickets) == 2 and (BASE / "cancel.json").exists()
    for i, ticket in enumerate(tickets, 1):
        row = ticket["value"]
        assert row["id"] == proof["old" if i == 1 else "new"]["id"]
        assert row["status"] == "cancelled" and not row.get("accepted")
        view = load(BASE / f"target-view-{i}.json")
        assert view["runtime"]["status"] == "cancelled"
        assert view["record"]["id"] == row["target_root"]
    runtime = src["runtime"]
    if runtime["status"] in ("cancelled", "completed"):
        write(BASE / "stopped.json", {"sender": runtime["status"], "tickets": tickets})
        return
    if runtime["cancel_requested"]:
        return
    args = dict(
        **load(BASE / "source.json"),
        target=expected,
        expected_revision=src["record"]["revision"],
        command_id=uuid4().hex,
        payload={
            "plan_revision_id": runtime["active_plan_revision_id"],
            "control_version": runtime["control_version"],
            "reason": "补件、重签和复派专项完成，停止隔离来源。没有业务交付或上线操作。",
        },
    )
    receipt = client.call("workflow.cancel", **args)
    write(BASE / "source-cancel.json", {"command": args, "receipt": receipt})


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "action",
        choices=[
            "compile",
            "setup",
            "start",
            "observe",
            "clarify",
            "confirm",
            "supplement",
            "change",
            "rework",
            "correct-attachment",
            "verify",
            "cancel",
            "stop-sender",
        ],
    )
    parser.add_argument("--expected")
    args = parser.parse_args()
    os.umask(0o077)
    BASE.mkdir(mode=0o700, exist_ok=True)
    assert __debug__ and not BASE.is_symlink() and not BASE.stat().st_mode & 0o077
    trial.OUTPUT = BASE
    trial.HOST = BASE / "host"
    trial.TARGET = BASE / "target.json"
    if args.action == "compile":
        return package(BASE / "sender")
    client = trial.connect()
    if args.action == "setup":
        return configure(client)
    if args.action == "start":
        return start(client)
    src, sign, tickets = observe(client)
    if args.action == "clarify":
        clarify(client, sign, src, args.expected)
    if args.action == "confirm":
        signoff(client, sign, src, tickets, args.expected)
    if args.action in ("change", "supplement"):
        answer(client, tickets, args.expected, args.action == "change")
    if args.action in ("rework", "correct-attachment"):
        rework(
            client,
            src,
            sign,
            tickets,
            args.expected,
            args.action == "correct-attachment",
        )
    if args.action == "verify":
        verify(client, tickets, args.expected)
    if args.action == "stop-sender":
        stop_sender(client, src, tickets, args.expected)
    if args.action == "cancel":
        verify(client, tickets, args.expected)
        new = tickets[-1]
        receipt = client.call(
            "workflow.delegation.cancel",
            **load(BASE / "source.json"),
            delegation_id=args.expected,
            expected_revision=new["revision"],
            command_id=uuid4().hex,
            reason="已完成隔离重签复派检查，停止专项，不启动重复的软件开发回归",
        )
        write(BASE / "cancel.json", receipt)


if __name__ == "__main__":
    main()
