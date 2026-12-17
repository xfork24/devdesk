"""Drive the original onboarding ZIP on a freshly created rsi_host --publish-sample.

The commands deliberately separate launch, reading evidence, answering a
question and acknowledging an exact, already reviewed output. No remote targets.
"""

import argparse
import json
import re
import sys
from pathlib import Path
from uuid import uuid4

from rsi_host import ROOT, write

sys.path.insert(0, str(ROOT / "tests/support"))
from host_session import access_payload

sys.path.insert(0, str(ROOT / "tests/entrypoints"))
from report_materials import material
from trial import Client


def setup_engineering(out, client):
    from base64 import b64encode

    import engineering_trial as probe

    assert out.parent == ROOT / "target/domain-onboarding/joint-live"
    probe.HOST = out
    probe.OUTPUT = out.parent
    probe.TARGET = probe.OUTPUT / "target.json"
    probe.setup(client)
    assert (out.parent / "saved.json").is_file(), (
        "Wait for the repository, then repeat setup"
    )
    archive = ROOT / "target/domain-onboarding/packages/domain-onboarding-0.2.0.zip"
    if not client.call("query.domain.active", domain_id="domain-onboarding").get(
        "active"
    ):
        probe.delegation.install(
            client, "domain-onboarding", b64encode(archive.read_bytes()).decode()
        )


def publish_software(client, out, scope):
    import engineering_trial as probe

    target = probe.load(out.parent / "target.json")
    entry = {
        "name": probe.ENTRY,
        "sources": [scope["project_id"]],
        "automatic": True,
        "origin_field": "origin",
        "result_ports": ["result"],
        "type_ref": "software-development.feature:1",
        "workflow_ref": probe.load(out.parent / "saved.json")["data"]["workflow_ref"],
    }
    result = client.call(
        "workflow.delegation.publish",
        **target,
        entry=entry,
        expected_revision=0,
        command_id=uuid4().hex,
    )
    write(out / "published.json", result)
    return target["project_id"]


def joint_request(client, out, scope, data):
    data["previous"] = (
        ROOT / "tests/fixtures/domain-models/report-plan.json"
    ).read_text()
    data["destination"] = publish_software(client, out, scope)
    data[
        "request"
    ] = """这是隔离试点项目，研发仓库中已有尚未上线的施工日报 1.0.0 源码。我要让现场人员一眼区分两张输入表，避免上传错文件。必须改现有页面再交付，现成模板不能直接满足，交给已指定的软件团队开发。计算保持现有规则不动，previous 是现行完整计算计划，请原样保留全部字段和值，不加字段。
资料员每天收工后在同一网页交工程量和人工两张固定格式的表，项目授权人员在批次记录中查看错误或下载结果。成功按版本保留，重复点击只处理一次，错误整批退回原提交人换掉错误文件再交。原件和结果留存、性能与权限遵守平台默认，不外发。每天一至三批，每表约 200 行，无硬性时限。试点项目名试点施工日报，无其他上线项目，接入主管负责回退。
第一行是表头。上海自然日按网页选择，跨天需先拆分。按项目和工区先分别求和，再一一匹配。工程量单位列须为 m3，项目或工区为小计、总计就跳过整行，人工表只有普通明细，单位 h。每笔都算，完全重复也要加。工效按总量除总工时四舍五入两位。缺值、公式、负数、日期不符、单位异常、隐藏行、无明细、缺任一侧、零分母整批退回。不用模板，按预期日报页 A1 日期、第 2 行五列表头、第三行起按项目工区升序输出数值，版式不作额外要求。以人工成品验收本例工程量30、工时12、工效2.50。原始表可转给研发，人工成品只供核对。
开发范围仅以下 2 个独立任务。仓库根目录就是完整包，目标 main。ui/web/quantity.mjs 内 quantityHint(filename) 未传、非字符串或去首尾空白后为空返回「请上传工程量表（单位 m3）」，否则返回「工程量表：」加去首尾空白的原名。ui/web/labour.mjs 内 labourHint(filename) 同理返回「请上传人工表（单位 h）」或「人工表：」加原名。中文引号不是内容，保留内部空白、大小写、扩展名。分别补独立回归测试放在 tests/，不得修改模型、其他模块或引入依赖。报告和合并后交接必须能由 Host 从仓库根目录构建。"""


def start(out, client, joint=False, *, samples=None, prepare_request=None, web=False):
    assert not (out / "case.json").exists()
    status = client.call("query.domain.active", domain_id="domain-onboarding")
    defaults = status["defaults"]
    epoch = status["epoch"]
    project = client.call(
        "domain.project.create",
        domain_id="domain-onboarding",
        epoch=epoch,
        title="施工日报联调",
        command_id=uuid4().hex,
    )["id"]
    scope = {"project_id": project, "domain_epoch": epoch}
    current = client.call("query.workspace", **scope)["active_project"]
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
    selection["standard_ref"] = "domain-onboarding.standard:9"
    selection["workflow_ref"] = "domain-onboarding.intake:1"
    assert selection["orchestration"]["mode"] == "agent_auto"
    client.call(
        "project.configuration.update",
        **scope,
        target=project,
        expected_revision=current["revision"],
        command_id=uuid4().hex,
        payload=selection,
    )
    if web:
        import subprocess

        write(out / "project.json", scope)
        return subprocess.run(
            ["node", Path(__file__).with_name("intake_web.mjs"), out, project],
            check=True,
            timeout=160,
        )
    samples = samples or ROOT / "target/domain-onboarding/samples/public"

    def upload(name):
        return client.upload(
            scope,
            material(name, (samples / name).read_bytes()),
            "reference" if name == "预期日报.xlsx" else "input",
        )

    owner = {"project_id": project, "epoch": epoch, "entity_id": str(uuid4())}
    data = {
        "title": "试点施工日报",
        "day": "2026-12-14",
        "request": "我每天要用工程量和人工两份表做施工日报，想在网页上交表和取回自动生成的日报。我上传了两份原表和一份做好的日报。请核实原件，先问我具体怎么算，尤其小计和重复行怎么处理。我还有补充的说明和截图。",
        "materials": [upload("工程量.xlsx"), upload("人工.xlsx")],
        "references": [upload("预期日报.xlsx")],
        "previous": "",
        "destination": "",
    }
    if out.name == "coverage-live":
        data["request"] += (
            "每天上海时间收工后由资料员在网页上选业务日期提交。日常一批，含补正峰值三批，每表通常200行，预计峰值500行，"
            "不因出现第501行拒收或截断。不设额外时限，按平台默认权限和留存，项目成员能下载。失败整批退回资料员更正后重交，"
            "同一批重复点击只算一次，保留已成功版本。仅一个新项目，由接入方负责回退。无需开发或外接收发。"
            "请用上传的原件当面复盘，重点问清是先接明细还是先汇总，我可以提供现场说明。"
        )
    if joint:
        joint_request(client, out, scope, data)
    if prepare_request:
        prepare_request(client, out, scope, data)
    entity = client.call(
        "domain.entity.put",
        **owner,
        type_ref="domain-onboarding.matter:1",
        command_id=uuid4().hex,
        expected_revision=0,
        data=data,
    )
    cfg = client.call(
        "query.work_configuration", **scope, owner_id=entity["id"], view="start"
    )["configuration"]
    assert cfg["data"]["orchestration"]["mode"] == "agent_auto"
    launch = dict(
        **owner,
        expected_revision=entity["revision"],
        command_id=uuid4().hex,
        work_configuration_ref=cfg["id"],
    )
    run = client.call("domain.workflow.start", **launch)
    execution = run["execution_id"]
    write(
        out / "case.json",
        {
            "root": execution,
            "scope": scope,
            "owner": entity["id"],
            "launch": launch,
            "data": data,
        },
    )
    client.call(
        "domain.entity.put",
        project_id=project,
        epoch=epoch,
        entity_id=execution,
        command_id=uuid4().hex,
        type_ref="domain-onboarding.tracking:1",
        expected_revision=0,
        data={"matter": entity["id"], "execution": execution},
    )
    assert run == client.call("domain.workflow.start", **launch)
    print("started", project, execution)


def status(out, client, case):
    scope = case["scope"]
    record = client.call(
        "query.orchestration",
        **scope,
        owner_id=case["owner"],
        view="current",
        workspace_only=False,
    )["record"]
    write(out / "orchestration.json", record)
    print("supervisor", record["data"]["status"])
    if not record["data"].get("root_instance_id"):
        return
    view = client.call(
        "query.domain.workflow",
        project_id=scope["project_id"],
        epoch=scope["domain_epoch"],
        execution_id=case["root"],
    )
    write(out / "view.json", view)
    steps = view["runtime"]["steps"]
    print(
        view["record"]["data"]["status"],
        [
            (
                s["step"],
                s["status"],
                str(s.get("reason"))[:350]
                if s["status"] in ["waiting_input", "failed"]
                else "",
            )
            for s in steps
            if s["status"] != "queued"
        ],
    )
    return view


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("out", type=Path)
    parser.add_argument("action", nargs="?", default="status")
    parser.add_argument("value", nargs="?")
    args = parser.parse_args()
    out = args.out.resolve()
    allowed = ROOT / "target/domain-onboarding"
    if (
        not __debug__
        or out
        not in (
            (allowed / "intake-live").resolve(),
            (allowed / "intake-retest").resolve(),
            (allowed / "intake-web-p5").resolve(),
            (allowed / "coverage-live").resolve(),
            (allowed / "joint-live/host").resolve(),
        )
        or out.stat().st_mode & 0o077
    ):
        raise ValueError(
            "Use an isolated, private trial directory and enable assertions"
        )
    url = json.loads((out / "ready.json").read_text())["url"]
    assert (
        re.fullmatch(r"http://127\.0\.0\.1:[1-9]\d*", url)
        and (out / "publisher.ed25519.pem").is_file()
    )
    client = Client(url, access_payload(url)["access_token"], timeout=90)
    if args.action == "setup":
        return setup_engineering(out, client)
    if args.action == "web":
        assert out.name in ("intake-live", "intake-retest", "intake-web-p5")
        return start(out, client, web=True)
    if args.action in ("start", "joint"):
        return start(out, client, args.action == "joint")
    case = json.loads((out / "case.json").read_text())
    view = status(out, client, case)
    if args.action != "status":
        interact(out, client, case, view, args)


def interact(out, client, case, view, args):
    scope = case["scope"]
    root = case["root"]
    if args.action == "reconcile":
        return reconcile(out, client, case)
    if view is None:
        if args.action == "review":
            print("Awaiting the supervisor's initial plan")
            return
        raise RuntimeError("The supervisor has not started the workflow yet")
    runtime = view["runtime"]
    if args.action == "answer":
        (step,) = [s for s in runtime["steps"] if s["status"] == "waiting_input"]
        assert (
            step["reason"]
            and args.value
            and step["step"] in ["interview", "requirements"]
        )
        reply = {
            "step": step["step"],
            "execution_id": step["id"],
            "expected_step_revision": view["step_revisions"][step["id"]],
            "control_version": runtime["control_version"],
            "plan_revision_id": runtime["active_plan_revision_id"],
            "input": args.value,
        }
        samples = ROOT / "target/domain-onboarding/samples/public"
        if not list(out.glob("answer-*.json")):
            reply["materials"] = [
                client.upload(
                    scope, material(n, (samples / n).read_bytes()), "step-supplement"
                )
                for n in ("说明.txt", "口径示例.png")
            ]
        cmd = dict(
            **scope,
            target=root,
            expected_revision=view["record"]["revision"],
            command_id=uuid4().hex,
            payload=reply,
        )
        receipt = client.call("workflow.step.input", **cmd)
        write(
            out / ("answer-" + cmd["command_id"] + ".json"),
            {"question": step["reason"], "command": cmd, "receipt": receipt},
        )
        print("Answered", step["id"], cmd["command_id"])
        return
    release = client.call("query.workflow_release", **scope, root=root)
    write(out / "release.json", release)
    if args.action == "holdout":
        from time import monotonic, sleep

        # Human approval and the manager accepting delivery are two commits.
        # Never seal against a replacement revision or send a second approval.
        deadline = monotonic() + 600
        while True:
            (decision,) = [
                d
                for d in release["decisions"]
                if d["kind"] == "requirements" and d["output"] == args.value
            ]
            assert decision["signed"], "Sign the exact requirements before sealing"
            if decision["status"] == "completed":
                break
            assert decision["status"] in ("waiting_confirmation", "awaiting_acceptance")
            if monotonic() >= deadline:
                raise TimeoutError("Waiting for manager acceptance of signed requirements")
            sleep(5)
            release = client.call("query.workflow_release", **scope, root=root)
        write(out / "release.json", release)
        day = "2026-12-15"
        folder = ROOT / "target/domain-onboarding/samples/holdout"
        evidence = out / ("sealed-" + args.value + ".json")
        if not evidence.exists():

            def upload(name, purpose="input"):
                return client.upload(
                    scope,
                    material(name, (folder / name).read_bytes()),
                    "holdout:" + purpose,
                )

            body = dict(
                **scope,
                root=root,
                requirements_output=args.value,
                command_id=uuid4().hex,
                day=day,
                materials=[upload("工程量.xlsx"), upload("人工.xlsx")],
                expected=upload("预期日报.xlsx", "expected"),
            )
            if not (release.get("holdout") or {}).get("required"):
                body["opt_in"] = True
            write(evidence, body)
        result = client.call(
            "workflow.release.holdout", **json.loads(evidence.read_text())
        )
        from trial import Invalid

        body = json.loads(evidence.read_text())
        assert result["sealed"] and result == client.call(
            "workflow.release.holdout", **body
        )
        try:
            client.call(
                "workflow.release.holdout",
                **{**body, "day": "2026-12-21", "command_id": uuid4().hex},
            )
        except Invalid as error:
            assert "不能覆盖" in str(error), error
            write(
                out / ("replay-" + args.value + ".json"),
                {"original": result, "rejected": str(error)},
            )
        else:
            raise AssertionError("An existing sealed holdout was replaced")
        print("Sealed", result["fingerprint"])
        return
    if args.action in ("audit", "partial", "feedback"):
        import intake_evidence

        if args.action == "feedback":
            return intake_evidence.feedback(out, client, case, release)
        return intake_evidence.audit(
            out, client, case, view, release, partial=args.action == "partial"
        )
    if args.action == "candidate":
        from candidate_check import run

        return run(out, client, case, release, args.value)
    if args.action == "repeat":
        return repeat_report(out, client, case, view, release)
    if args.action == "first":
        return first_report(out, client, case, release)
    if args.action == "review":
        print("Holdout", (release.get("holdout") or {}).get("state"))
        for decision in release["decisions"]:
            if decision["status"] == "waiting_confirmation":
                print(json.dumps(decision, ensure_ascii=False))
        print(
            "Jobs",
            [(j["value"]["state"], j["value"].get("error")) for j in release["items"]],
        )
        return
    if args.action == "coverage":
        return verify_coverage(out, client, case, release, args.value)
    if args.action == "approve":
        return approve(out, client, case, view, release, args.value)
    raise ValueError(args.action)


def reconcile(out, client, case):
    """Stop a pre-consumption launch only. Never replay input or infer business acceptance."""
    from time import sleep

    scope = case["scope"]

    def current():
        return client.call(
            "query.orchestration",
            **scope,
            owner_id=case["owner"],
            view="current",
            workspace_only=False,
        )["record"]

    before = current()
    assert before["data"]["status"] == "needs_reconciliation"
    sid = before["data"]["session_id"]

    def read(cursor):
        return client.call("query.session", **scope, id=sid, limit=100, cursor=cursor)

    snapshot = read(0)
    turn = snapshot["active_turn"]
    assert turn["status"] == "needs_reconciliation" and turn["consumed"] is False
    assert snapshot["executions"] and all(
        worker["writer_revoked"] and worker["status"] == "released"
        for worker in snapshot["executions"]
    )
    events = []
    for _ in range(100):
        events.extend(e for e in snapshot["events"] if e["turn_id"] == turn["id"])
        if not snapshot.get("next_cursor") or not snapshot["events"]:
            break
        snapshot = read(snapshot["next_cursor"])
    else:
        raise RuntimeError("Incomplete original operation history")
    assert events and events[-1]["content"] in (
        "recovery_stopped_writer_outcome_unknown",
        "host_shutdown_stopped_writer_outcome_unknown",
    )
    assert not any(e["kind"] not in ["user", "status"] for e in events)

    def control(method, record):
        return client.call(
            "orchestration." + method,
            **scope,
            target=record["id"],
            expected_revision=record["revision"],
            command_id=uuid4().hex,
            payload={"epoch": record["data"]["epoch"]},
        )

    path = out / ("recovery-" + turn["id"] + ".json")
    evidence = {
        "before": before,
        "turn": turn,
        "status": [e["content"] for e in events if e["kind"] == "status"],
    }
    write(path, evidence)
    control("takeover", before)
    for _ in range(30):
        snap = read(0)
        if snap["active_turn"] is None:
            break
        sleep(1)
    assert (
        snap["active_turn"] is None
        and snap["turns"][0]["id"] == turn["id"]
        and snap["turns"][0]["status"] == "cancelled"
        and not snap["turns"][0]["consumed"]
    )
    paused = current()
    assert paused["data"]["status"] == "paused" and paused["data"]["session_id"] == sid
    reply = control("resume", paused)["controller"]
    assert reply["root_instance_id"] == case["root"] and reply["status"] == "active"
    write(
        path,
        {
            **evidence,
            "after_epoch": reply["epoch"],
            "prior_status": "cancelled",
            "input_replayed": False,
        },
    )
    print("Successor confirmed", case["root"], reply["epoch"])


def verify_requirements(out, client, case, release, item):
    output = item["output"]
    data = item["data"]
    assert (
        data["complete"]
        and not data["open"]
        and data["coverage"]
        and not release["builds"]
    )
    assert (
        data["day"] == case["data"]["day"]
        and data["materials"] == case["data"]["materials"]
    )
    plan = data["plan"]
    assert plan["compute"]["op"] == "divide"
    assert (
        plan["compute"]["scale"] == 2
        and plan["compute"].get("rounding", "half_up") == "half_up"
    )
    assert [s["value"] for s in plan["sources"]] == ["工程量", "工时"]
    preview = client.call(
        "material.process",
        **case["scope"],
        command_id="preview-" + output,
        operation="preview",
        plan=plan,
        day=data["day"],
        materials=data["materials"],
    )
    assert preview["row_count"] == 1 and not preview["partial"]
    assert preview["samples"][0]["values"] == ["一", "A", "30", "12", "2.50"]
    assert [s["included"] for s in preview["sources"]] == [2, 2]
    assert [s["excluded"] for s in preview["sources"]] == [1, 0]
    write(out / ("trial-" + output + ".json"), preview)
    if case["data"]["destination"]:
        assert plan == json.loads(case["data"]["previous"])
    else:
        quantity, labor = plan["sources"]
        assert set(quantity["subtotal_labels"]) == {"小计", "总计"}
        assert not labor.get("subtotal_labels"), "Only quantity subtotals were excluded"
        assert quantity["unit_column"] == "单位" and quantity["unit"] == "m3"
        assert labor["unit"] == "h" and not labor.get("unit_column")
        assert all(
            s["keys"] == ["项目", "工区"]
            and s["date"] == "日期"
            and s.get("hidden", "reject") == "reject"
            and not s.get("allow_negative")
            for s in plan["sources"]
        )
    return preview


def verify_coverage(out, client, case, release, output):
    """Check independent findings against the new analyst response, without signing."""
    (item,) = [
        d
        for d in release["decisions"]
        if d["kind"] == "requirements" and d["output"] == output
    ]
    assert item["status"] == "waiting_confirmation" and item["signed"] is False
    assert not release["items"]
    # Coverage exercises the analyst's plan before an installation is authorized.
    domain = item["data"]["plan"]["domain"]
    assert domain["name"] == case["data"]["title"] and domain["id"]
    preview = verify_requirements(out, client, case, release, item)
    findings = item["audit"]["findings"]
    data = item["data"]
    topics = {
        "sources",
        "processing",
        "delivery",
        "exceptions",
        "engineering",
        "validation",
    }
    for rows in (findings["checks"], data["coverage"]):
        assert len(rows) == len(topics) and {r["topic"] for r in rows} == topics
        assert all(r["evidence"].strip() for r in rows)
    assert all(r["resolution"].strip() for r in data["coverage"])
    assert findings["counterexamples"] and all(
        isinstance(item, str) and item.strip() for item in findings["counterexamples"]
    )
    # Only the deliberately incomplete case requires a positive finding.
    # In a complete interview the reviewer may report zero issues. Any
    # unsolicited resolution or unresolved finding below is still rejected.
    assert isinstance(findings["missing"], list)
    if out.name == "coverage-live":
        assert findings["missing"]
    expected = {(m["id"], m["topic"]) for m in findings["missing"]}
    resolutions = data["resolutions"]
    assert len(expected) == len(findings["missing"]) == len(resolutions)
    assert expected == {(m["id"], m["topic"]) for m in resolutions}
    assert all(m["resolution"].strip() and m["evidence"].strip() for m in resolutions)
    write(
        out / "coverage-verified.json",
        {
            "root": case["root"],
            "unsigned": item,
            "preview": preview,
        },
    )
    print("Verified unsigned H1", output, len(topics), len(expected))


def approve(out, client, case, view, release, output):
    # A human reviewer or their expressly authorized test driver first reads
    # the complete report using "review", then pins the precise output here.
    assert not release["items"]
    (step,) = [
        s for s in view["runtime"]["steps"] if s["status"] == "waiting_confirmation"
    ]
    (item,) = [
        r
        for r in release["decisions"]
        if r["output"] == output and r["status"] == "waiting_confirmation"
    ]
    name = step["step"]
    assert item["kind"] == name and step["outputs"]["result"] == output
    assert item["signed"] is False and item["accept_result"] is False
    data = item["data"]
    if name == "requirements":
        assert data["plan"]["domain"]["id"] == "construction-daily"
        verify_requirements(out, client, case, release, item)
    else:
        from candidate_check import bound_candidate

        candidate = bound_candidate(release, data["archive_sha256"], view)
        assert candidate["signature"] == "trusted"
        assert candidate["trial"]["trial"]["audit"]["totals"] == ["30", "12"]
        assert release["holdout"]["state"] == "passed"
        content = client.post(
            "/materials/content", {**case["scope"], "reference": candidate["sample"]}
        )
        check_excel(
            content,
            candidate["sample"]["sha256"],
            ROOT / "target/domain-onboarding/samples/public",
        )
        (out / "trial.xlsx").write_bytes(content)
        if case["data"]["destination"]:
            assert candidate["implementation"]["route"] == "delegated"
            assert (
                candidate["manifest"]["handoff"]["archive_sha256"]
                == data["archive_sha256"]
            )
        else:
            assert candidate["implementation"]["route"] == "direct"
            assert (
                client.call(
                    "query.workflow_delegation", **case["scope"], root=case["root"]
                )["items"]
                == []
            )
        if name == "acceptance":
            from batch_trace import review_pending

            trace = review_pending(client, case, view, release)
            assert trace["output"] == output and trace["archive"] == data["archive_sha256"]
            if out.name == "intake-web-p5":
                web = trace["reads"]["resubmitted"]["web"]
                assert web["rows"] == 500
                third, fourth, failed = web["results"]
                assert third["counts"] == [500, 500] and third["totals"] == ["3500", "4000"]
                assert fourth["counts"] == [501, 500] and fourth["totals"] == ["3507", "4000"]
                assert {r["case"] for r in web["rpc_rejections"]} == {
                    "missing", "formula", "negative", "hidden", "column",
                    "empty", "unit", "unpaired", "zero",
                }
                assert all(r["execution_id"] in json.dumps(data["checks"]) for r in (third, fourth, failed))
            proof_dir = out / ("pre-h2-" + output)
            write(proof_dir / "tester-reads.json", trace)
            proof = json.loads((proof_dir / "verified.json").read_text())
            assert (
                proof["archive"]
                == data["archive_sha256"]
                == release["holdout"]["archive_sha256"]
            )
            assert proof["output"] == output and proof["build"] == candidate["build_id"]
            expected_cases = ["duplicate", "peak"]
            if not case["data"]["destination"]:
                expected_cases.append("subtotal-column")
            assert [v["case"] for v in proof["cases"]] == expected_cases
            if not case["data"]["destination"]:
                assert set(proof["rejections"]) == {"combined", "zero", "formula"}
            for v in proof["cases"]:
                folder = proof_dir / v["case"]
                check_excel(
                    (folder / "rendered.xlsx").read_bytes(),
                    v["receipt"]["reference"]["sha256"],
                    folder,
                )
            ref = release["holdout"]["sample"]
            check_excel(
                client.post("/materials/content", {**case["scope"], "reference": ref}),
                ref["sha256"],
                ROOT / "target/domain-onboarding/samples/holdout",
            )
            assert (
                data["passed"]
                and data["checks"]
                and data["sample_sha256"] == candidate["sample"]["sha256"]
            )
        else:
            assert data["domain"] == "construction-daily"
            assert data["title"] == case["data"]["title"]
            assert data["baseline"] == {
                "pilot": None,
                "projects": [],
                "active": None,
                "impacts": [],
            }
            for unrelated in (
                case["scope"]["project_id"],
                case["data"]["destination"],
                candidate["trial"]["trial"]["project_id"],
            ):
                assert not unrelated or unrelated.lower() not in data["summary"].lower()
            proof_dir = out / ("pre-h3-" + output)
            proof = json.loads((proof_dir / "verified.json").read_text())
            assert proof["archive"] == data["archive_sha256"]
            assert proof["output"] == output and proof["build"] == candidate["build_id"]
            (extra,) = proof["cases"]
            assert extra["case"] == "over-peak"
            extra_dir = proof_dir / "over-peak"
            check_excel(
                (extra_dir / "rendered.xlsx").read_bytes(),
                extra["receipt"]["reference"]["sha256"],
                extra_dir,
            )
            if "requirements_confirmation" in data:
                assert data["requirements_confirmation"] == candidate["requirements"]
                assert data["open"] == []
            assert name == "release" and all(
                candidate[k] == data[k]
                for k in ("domain", "title", "review_digest", "baseline")
            )
    command = dict(
        **case["scope"],
        target=case["root"],
        expected_revision=view["record"]["revision"],
        command_id=uuid4().hex,
        payload={
            "step": name,
            "execution_id": step["id"],
            "input_digest": step["input_digest"],
            "outputs": step["outputs"],
            "accept_result": False,
            "reason": "已核对隔离合成样例，按授权代办本次测试确认。仅限该输出与本测试数据集。",
        },
    )
    receipt = client.call("workflow.step.confirm", **command)
    write(
        out / (name + "-" + output + ".json"),
        {"decision": item, "command": command, "receipt": receipt},
    )
    print("Confirmed", name, output)


def check_excel(content, sha, folder):
    from hashlib import sha256
    from io import BytesIO

    from openpyxl import load_workbook
    from verify import compare_expected

    assert sha256(content).hexdigest() == sha
    reference = (folder / "预期日报.xlsx").read_bytes()
    assert compare_expected(material("预期日报.xlsx", reference), content)["verified"]
    wb = load_workbook(BytesIO(content))
    ws = wb["日报"]
    assert list(ws.values) == list(
        load_workbook(folder / "预期日报.xlsx")["日报"].values
    )
    assert all(c.data_type != "f" for row in ws.rows for c in row)


def repeat_report(out, client, case, view, release):
    """A different business day must run independently after onboarding closes."""
    import subprocess

    from report_samples import generator

    (job,) = [item["value"] for item in release["items"]]
    first = json.loads((out / "first.json").read_text())["job"]
    assert view["runtime"]["status"] == "completed"
    assert job["state"] == "handed_over" and job["first"] == first["first"]
    folder = out / "repeat"
    day = "2026-12-17"
    # 500 records on each side, 50 strictly identical readings per group.
    # Joining before aggregation would multiply each total by 50.
    keys = [f"B{i:02d}" for i in range(10)]
    example = (
        day,
        [("二", key, 9) for key in reversed(keys)] * 50,
        [("二", key, 8) for key in keys] * 50,
        [["二", key, 450, 400, 1.13] for key in keys],
        [4500, 4000],
    )
    generator.create_case(out, "repeat", example)
    subprocess.run(
        [
            "node",
            ROOT / "tests/entrypoints/report_browser.mjs",
            client.origin,
            job["project"],
            folder,
            day,
            "repeat",
            "hints" if case["data"]["destination"] else "daily",
        ],
        check=True,
        timeout=220,
    )
    receipt = json.loads((folder / "receipt.json").read_text())
    assert len(receipt["starts"]) == 1
    check_excel(
        (folder / "rendered.xlsx").read_bytes(), receipt["reference"]["sha256"], folder
    )
    current = status(out, client, case)
    assert current["runtime"]["status"] == "completed"
    jobs = client.call("query.workflow_release", **case["scope"], root=case["root"])[
        "items"
    ]
    assert len(jobs) == 1 and jobs[0]["value"]["first"] == first["first"]
    write(
        folder / "verified.json",
        {"release": job["release_id"], "receipt": receipt, "totals": example[4]},
    )
    print("Independent repeat, 500 + 500 rows", receipt["reference"]["sha256"])


def first_report(out, client, case, release):
    import subprocess
    from time import monotonic, sleep

    from report_samples import generator

    (job,) = [item["value"] for item in release["items"]]
    assert job["state"] == "awaiting_first" and len(set(job["approvals"])) == 3
    assert job["installed_digest"] == job["candidate"]["archive"]["sha256"]
    assert all(
        list(out.glob(tag + "-*.json"))
        for tag in ("requirements", "acceptance", "release")
    )
    start = monotonic()
    generator.create_case(out, "pilot", generator.CASES["pilot"])
    pilot = out / "pilot"
    day = generator.CASES["pilot"][0]
    assert day != case["data"]["day"]
    subprocess.run(
        [
            "node",
            ROOT / "tests/entrypoints/report_browser.mjs",
            client.origin,
            job["project"],
            pilot,
            day,
            "reject",
            "hints" if case["data"]["destination"] else "pilot",
        ],
        check=True,
        timeout=220,
    )
    deadline = monotonic() + 70
    while monotonic() < deadline:
        items = client.call(
            "query.workflow_release", **case["scope"], root=case["root"]
        )["items"]
        assert len(items) == 1
        current = items[0]["value"]
        if current["state"] == "handed_over":
            assert current["release_id"] == job["release_id"] and current["first"][
                "audit"
            ]["totals"] == ["41", "19"]
            receipt = json.loads((pilot / "receipt.json").read_text())
            assert receipt["project_id"] == job["project"]
            assert len(receipt["starts"]) == len(set(receipt["starts"])) == 2
            assert receipt["reference"]["sha256"] == current["first"]["sha256"]
            (workbook,) = client.call(
                "query.domain.entities",
                project_id=job["project"],
                epoch=current["epoch"],
                types=["construction-daily.workbook:1"],
            )["records"]
            assert workbook["id"] == current["first"]["entity"]
            assert workbook["data"]["sha256"] == current["first"]["sha256"]
            check_excel(
                (pilot / "rendered.xlsx").read_bytes(),
                current["first"]["sha256"],
                pilot,
            )
            write(out / "first.json", {"job": current, "elapsed": monotonic() - start})
            print("Received", current["release_id"], current["first"]["sha256"])
            return
        sleep(0.8)
    raise TimeoutError("No verified hand-off")


if __name__ == "__main__":
    main()
