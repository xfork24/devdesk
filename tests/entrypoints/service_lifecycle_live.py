"""Exercise A/B/C/D against the service-live host prepared by joint_engineering.

Use prepare first. A, D and B open new cases. C is a separate cancellable
request. Every business decision is an explicit signed website visit. No
Agent outputs, Delegation records, install results or service data are seeded.
"""

import argparse
import base64
import csv
import hashlib
import io
import json
import os
import re
import subprocess
import sys
import time
from collections import defaultdict
from contextlib import contextmanager
from datetime import datetime, timedelta
from pathlib import Path

from domain_client import Client
from domain_services import ROOT, uid, wait
from service_lifecycle import DOMAIN, FLOW, SCOPE, SERVICE, create, grant
from service_lifecycle_web import visit

JOINT = ROOT / "tests/live/domain_onboarding"
TARGET = "work-area-summary"
BUSINESS = "shift-summary"
DEPENDENCIES = ("feasibility", "solution-design", "prototype", "verification")
IMPLEMENTATION = ("package-delivery", "package-change", "package-repair")
ROWS = """id,area,time,quantity
R1,A,2026-12-15 23:30,2
R2,A,2026-12-16 00:00,3
R3,A,2026-12-16 05:59,4
R4,A,2026-12-16 06:00,5
R5,B,2026-12-16 01:00,6
"""
PROBE = """id,area,time,quantity
Q1,007,2026-12-15 08:00,2
Q2,7,2026-12-15 08:00,3
"""


def save(path, data):
    path.write_text(json.dumps(data, ensure_ascii=False, indent=2))


def load(path):
    return json.loads(path.read_text())


def trial_root(path):
    root = path.absolute()
    if (
        root.parent != ROOT / "target/domain-onboarding"
        or root.resolve() != root
        or not re.fullmatch(r"service-live-\d{8,12}", root.name)
        or root.stat().st_mode & 0o077
    ):
        raise ValueError("Use a private isolated joint_engineering host-v2 run")
    return root


def check_root(path):
    root = trial_root(path)
    url = load(root / "host/ready.json")["url"]
    assert re.fullmatch(r"http://127\.0\.0\.1:\d+", url)
    client = Client(url)
    assert client.call("query.workspace")["data_root"] == str(root / "host/data/core")
    return root, client


def dependency(client, scope, project, services):
    bindings = {}
    for service in services:
        binding = client.call(
            "service.bind",
            **scope,
            enabled=True,
            source="site",
            target_project_id=project,
            target_version=1,
            target_service="software-development." + service,
        )
        bindings[service] = binding["binding_id"]
    return bindings


def prepare(root, client, archive):
    sys.path.insert(0, str(JOINT))
    from joint_engineering import setup_onboarding_v2

    source = root / "lifecycle/source.json"
    if not source.exists():
        # Install only the consumer package. No candidate, service or
        # implementation of the business being commissioned exists yet.
        project = create(client, archive)
        save(source, project)
    project = load(source)
    current = client.call("query.domain.active", domain_id=DOMAIN)
    assert (
        current["active"]["digest"] == hashlib.sha256(archive.read_bytes()).hexdigest()
    )
    if not (root / "onboarding-saved.json").exists():
        setup_onboarding_v2(root, client, project, current["defaults"])
    if not (root / "published.json").exists():
        subprocess.run(
            [
                sys.executable,
                JOINT / "joint_engineering.py",
                "setup-v2",
                "--output",
                root,
                "--source-project",
                project["project_id"],
            ],
            check=True,
        )
    recipient = load(root / "target.json")["project_id"]
    scope = {"project_id": project["project_id"], **SCOPE}
    client.call("service.publish", **scope, enabled=True)
    bindings = dependency(client, scope, recipient, DEPENDENCIES)
    save(root / "lifecycle/technical.json", bindings)
    save(root / "lifecycle/scope.json", scope)
    print(
        json.dumps({"ready": True, "service": SERVICE, "technical": list(DEPENDENCIES)})
    )


@contextmanager
def visit_as(client, scope, role="requester", subject=None, source="site", **options):
    actor = subject or ("applicant" if role == "requester" else "signed-" + role)
    who = grant(
        client,
        scope,
        role=role,
        subject=actor,
        source=source,
        ttl_seconds=900,
        **options,
    )
    try:
        yield who
    finally:
        # The same subject can return on a different visit without reusing the token.
        if getattr(who, "grant_id", None):
            client.call("service.revoke", **scope, grant_id=who.grant_id)


def hot_target(client, scope):
    client.call(
        "service.target", **scope, source="site", target_domain=TARGET, enabled=True
    )


def request_input(root, name, person, client):
    baseline = load(root / "discovery.json")["revision"]
    if name in ("D", "B"):
        previous = "D" if name == "B" else "A"
        result = load(root / f"lifecycle/{previous}/request.json")
        prior = person.rpc("get", request_id=result["request_id"])
        assert prior["status"] == "completed"
        proof = load(root / f"lifecycle/{previous}/proof.json")
        release = client.call(
            "query.workflow_release",
            project_id=prior["project_id"],
            root=proof["workflow_id"],
        )
        (job,) = [
            entry["value"]
            for entry in release["items"]
            if entry["value"]["release_id"] == prior["result"]["deployment_ref"]
        ]
        assert job["state"] == "handed_over"
        baseline = job["candidate"]["manifest"]["source"]["commit"]
        assert re.fullmatch(r"[0-9a-f]{40}", baseline)
    common = (
        f"新加坡业务。目标领域 {TARGET}，本次授权的隔离软件源基线为 {baseline}，包目录为 .。"
        "只向研发转交本段获准的说明和合成数据，不传原件、目录、令牌或留验答案。"
        "交付无 UI 的可调用处理器，需真实研发和独立验收。用户上传的所有文件都是合成示例。"
        "批准范围限本隔离项目，使用受管临时开发环境。试点 source=site，subject=pilot，ttl_seconds=3600。"
        "不允许额外 RPC 权限，按已确认的匿名样例试装。"
    )
    details = (
        "对外服务 work-area-summary.summarize v1，业务 shift-summary。"
        "输入 csv 为 CSV 原文，列 id,area,time,quantity。按业务日与工区汇总数量，工区不得串区。"
        "结果 rows 是按 area,day 排序的对象数组，每项 area,day（YYYY-MM-DD）,quantity。"
        "结果 detail 为 JSON 明细文件编号，文件为原始行数组，每行保留 id、原始 time、area 和 quantity。"
        "重复编号、缺数量、非法时间均整批拒绝且说明行号，不交付部分结果。"
        "首单用五行公开样例。达到 H1 前先补问时区、去重和交付方式。"
    )
    payload = {
        "title": "工区作业汇总 " + name,
        "frontend": "headless",
        "delivery_modes": ["none"],
    }
    if name == "C":
        # Exercise cancellation separately. The applicant already knows the
        # identity rule established by the exploratory case.
        payload.update(
            intent="create",
            request=common
            + details
            + "首版按新加坡自然日。工区必须逐字符按原始文本分组，007 和 7 分别汇总为 2 和 3。"
            "编码来源失真时须退回补件。探测样例单独验证，不混入五行样例。"
            "这些口径已明确。请一次询问其余必要事项，完成访谈并独立复核。"
            "研发阶段请核实列含义，时区可引用 H1。委托仅限本次隔离试验。",
        )
    elif name == "A":
        payload.update(
            intent="create",
            request=common
            + details
            + "首版按自然日。另一个独立探测样例需要先完成技术可行性、方案对照和隔离实验。"
            "先向我问时区、去重和交付方式并等我补件。第一轮再用数值解释验证是否会串区，比较原始编码与数值解释，要求每个原始工区分别保留其数量，不按行计数。把实际反例交我决定，再按决定独立复验。"
            "只使用单独探测样例的两条模拟数据，不要与五行样例合并。"
            "研发时核实列含义，时区已确认时可引用 H1。",
        )
    else:
        catalog = person.rpc("query", operation="targets", input={})["targets"]
        (package,) = [item for item in catalog if item["id"] == TARGET]
        assert prior["result"]["package_digest"] == package["baseline_ref"]
        assert any(row["id"] == BUSINESS for row in package["businesses"])
        if name == "D":
            payload.update(
                intent="add",
                request=common
                + "增设独立业务 record-count，服务 work-area-summary.count v1。输入 csv，返回 count 整数。"
                "保留原汇总服务、原权限、已有数据，回归原服务。",
            )
        else:
            original = load(root / "lifecycle/A/request.json")
            payload.update(
                intent="modify",
                previous_request_id=original["request_id"],
                request=common
                + details
                + "修改 shift-summary 的夜班边界为每天 05:00；其余规则与已发布业务保持不变。"
                "研发时请确认交班边界并列出旧业务回归和回退方案。",
            )
        payload["target"] = {
            "business_id": "record-count" if name == "D" else BUSINESS,
            "baseline_ref": package["baseline_ref"],
        }
    return payload


def submit(root, client, scope, name, out):
    if (out / "request.json").exists():
        raise ValueError("This case exists. Use status or respond to resume it.")
    if name in ("B", "D"):
        hot_target(client, scope)
    files = []
    for label, body in [("公开样例.csv", ROWS), ("独立探测.csv", PROBE)]:
        path = out / label
        path.write_text(body)
        files.append(str(path))
    with visit_as(client, scope) as person:
        request = request_input(root, name, person, client)
        save(out / "submission.json", request)
        receipt = visit(person, out / "submit", input=request, files=files)
        save(out / "request.json", receipt)
        print(json.dumps(receipt, ensure_ascii=False))


def audit(client, scope, id, out):
    epoch = client.call("query.domain.active", domain_id=DOMAIN)["epoch"]
    project = scope["project_id"]
    items = client.call(
        "query.domain.entities",
        project_id=project,
        epoch=epoch,
        types=[FLOW, DOMAIN + ".tracking:1"],
    )["records"]
    links = [
        r
        for r in items
        if r["type_ref"] == DOMAIN + ".tracking:1" and r["data"]["matter"] == id
    ]
    if not links:
        return None, None
    assert len(links) == 1 and len([r for r in items if r["id"] == id]) == 1
    execution = links[0]["data"]["execution"]
    release = client.call("query.workflow_release", project_id=project, root=execution)
    tickets = client.call(
        "query.workflow_delegation", project_id=project, root=execution
    )["items"]
    rows = [
        {
            "id": x["value"]["id"],
            "status": x["value"]["status"],
            "revision": x["value"]["request"]["revision"],
            "definition": x["value"]["source_basis"].get("confirmation_id"),
            "service": x["value"]["request"]["data"]["service"],
        }
        for x in tickets
    ]
    assert len({x["revision"] for x in rows}) == len(rows)
    proof = {
        "request_id": id,
        "workflow_id": execution,
        "tickets": rows,
        "progress": release["progress"],
        "confirmations": {
            d["kind"]: d["confirmation_id"]
            for d in release["decisions"]
            if d["signed"] and not d["withdrawn"] and not d["invalidated"]
        },
        "statuses": [
            [d["kind"], d["status"], d["signed"]]
            for d in release["decisions"]
            if not d["withdrawn"] and not d["invalidated"]
        ],
    }
    prior = out / "proof.json"
    if prior.exists():
        old = load(prior)
        assert old["workflow_id"] == execution
        if any(
            old.get(key) != proof[key]
            for key in ("statuses", "tickets", "confirmations")
        ):
            with (out / "history.ndjson").open("a") as file:
                print(json.dumps(old, ensure_ascii=False), file=file)
    save(out / "proof.json", proof)
    return proof, release


def record_exchange(out, request_id, body, result):
    """Archive only this synthetic website request, never headers or file bytes."""
    if body.get("params", {}).get("request_id") != request_id:
        return
    if body.get("method") not in {"service.respond", "service.cancel", "service.get"}:
        return
    with (out / "website-rpc.ndjson").open("a") as f:
        print(
            json.dumps(
                {
                    "time_ms": time.time_ns() // 1000000,
                    "request": body,
                    "response": result,
                },
                ensure_ascii=False,
            ),
            file=f,
        )


def respond(args, client, scope, snapshot, out):
    i = snapshot["interaction"]
    if not i:
        raise ValueError("No live interaction")
    role = i["role"]
    if args.choice not in i["actions"]:
        raise ValueError("Choose an action offered by this interaction")
    data = i["data"]
    sha = data.get("sha256")
    if sha and sha != args.sha256:
        raise ValueError("Read the current review document and pass its SHA-256")
    if not args.interaction or i["interaction_id"] != args.interaction:
        raise ValueError("Use the current interaction ID")
    answer = {}
    properties = i["schema"].get("properties", {})
    if args.note and args.note.strip():
        # The website trims these form fields before creating the receipt.
        answer["input" if "input" in properties else "reason"] = args.note.strip()
    if getattr(args, "retest", None):
        if args.choice != "return" or "retest" not in properties:
            raise ValueError("Only an H2 return may supply a repro case")
        answer["retest"] = json.loads(Path(args.retest).read_text(encoding="utf-8"))
    if "intent" in properties:
        answer["intent"] = args.intent
    if args.suggestion and args.suggestion.strip():
        answer["suggestion"] = args.suggestion.strip()
    assert set(answer) <= set(properties)
    rid = snapshot["request_id"]
    with visit_as(client, scope, role) as person:
        person.on_rpc = lambda body, result: record_exchange(out, rid, body, result)
        result = visit(
            person,
            out / ("decision-" + i["interaction_id"]),
            id=rid,
            action=args.choice,
            answer=answer,
            interaction_id=i["interaction_id"],
            role=role,
            sha256=sha,
            files=[str(p.resolve(strict=True)) for p in args.file],
        )
    with (out / "responses.ndjson").open("a") as f:
        print(
            json.dumps(
                {
                    "request_id": rid,
                    "interaction_id": i["interaction_id"],
                    "sha256": sha,
                    "role": role,
                    "action": args.choice,
                    "answer": answer,
                },
                ensure_ascii=False,
            ),
            file=f,
        )
    print(json.dumps(result, ensure_ascii=False))


def expected(source, cutoff):
    rows = list(csv.DictReader(io.StringIO(source)))
    sums = defaultdict(int)
    for row in rows:
        day = datetime.strptime(row["time"] + "+0800", "%Y-%m-%d %H:%M%z") - timedelta(
            hours=cutoff
        )
        sums[row["area"], day.date().isoformat()] += int(row["quantity"])
    return [
        {"area": area, "day": day, "quantity": amount}
        for (area, day), amount in sorted(sums.items())
    ]


def verify_detail(result, files, source, cutoff):
    # The signed summary contract exposes the one business detail only.
    # Implementation notes belong in the engineering project.
    assert set(result["result"]) == {"rows", "detail"}
    assert result["result"]["rows"] == expected(source, cutoff)
    assert len(files) == len(result["files"]) == 1
    artifact = result["files"][0]
    assert artifact["kind"] == "final"
    assert artifact["file_id"] == result["result"]["detail"]
    assert artifact["sha256"] == files[0]["sha256"]
    original = list(csv.DictReader(io.StringIO(source)))
    raw = base64.b64decode(files[0]["content"], validate=True)
    assert hashlib.sha256(raw).hexdigest() == artifact["sha256"]
    content = json.loads(raw)
    assert isinstance(content, list)
    assert len(content) == len(original)
    by_id = {row["id"]: row for row in content}
    for row in original:
        actual = by_id[row["id"]]
        assert set(actual) == set(row)
        assert actual["time"] == row["time"] and actual["area"] == row["area"]
        assert not isinstance(actual["quantity"], bool)
        assert actual["quantity"] in (row["quantity"], int(row["quantity"]))


def verify_sample(person, out, source, cutoff, label):
    task = visit(person, out / ("submit-" + label), input={"csv": source})
    rid = task["request_id"]
    result = wait(person, rid, ["completed"])
    files = visit(person, out / ("download-" + label), id=rid, action="download")[
        "downloads"
    ]
    verify_detail(result, files, source, cutoff)
    save(out / (label + ".json"), result)


def pilot(client, scope, proof, release, out, name, discovery=False):
    (job,) = [
        e["value"] for e in release["items"] if e["value"]["state"] != "rolled_back"
    ]
    plan = job["candidate"]["plan"]
    spec = plan["pilot"]
    assert spec["source"] == "site" and spec["subject"] == "pilot"
    target = {
        "project_id": job["project"],
        "service": plan["service"],
        "version": plan["version"],
    }
    with visit_as(client, target, subject="pilot") as person:
        if not discovery and job["state"] == "awaiting_first":
            receipt = visit(person, out / "first", input=plan["first"]["input"])
            save(out / "first-request.json", receipt)
            result = wait(person, receipt["request_id"], ["completed"])
            files = visit(
                person,
                out / "first-download",
                id=receipt["request_id"],
                action="download",
            )
            save(out / "first-result.json", result)
            if name != "D":
                verify_detail(result, files["downloads"], ROWS, 6 if name == "B" else 0)
        deadline = time.monotonic() + 150
        states = []
        while True:
            current = client.call(
                "query.workflow_release",
                project_id=scope["project_id"],
                root=proof["workflow_id"],
            )
            (active,) = [
                e["value"]
                for e in current["items"]
                if e["value"]["release_id"] == job["release_id"]
            ]
            if not states or states[-1] != active["state"]:
                states.append(active["state"])
                save(
                    out
                    / (
                        "verification-states.json" if discovery else "pilot-states.json"
                    ),
                    states,
                )
            if active["state"] in ("failed", "rolled_back", "cancelled", "blocked"):
                raise RuntimeError("Trial stopped at " + active["state"])
            catalog = person.rpc("list")["items"]
            if active["state"] == "handed_over" and any(
                entry["id"] == plan["service"] and entry["version"] == plan["version"]
                for entry in catalog
            ):
                break
            if time.monotonic() > deadline:
                raise TimeoutError("No effective service discovered")
            time.sleep(1)
        save(out / "catalog.json", catalog)
        if not discovery:
            return
        assert active["state"] == "handed_over"
        if name != "D":
            verify_sample(person, out, ROWS, 6 if name == "B" else 0, "public")
            verify_sample(person, out, PROBE, 0, "probe")
            for invalid in [
                ROWS + "R1,A,2026-12-15 23:30,2\n",
                ROWS.replace("23:30,2", "23:30,"),
                ROWS.replace("23:30", "25:30"),
            ]:
                rid = person.rpc("submit", request_key=uid(), input={"csv": invalid})[
                    "request_id"
                ]
                rejected = wait(person, rid, ["failed"])
                assert not rejected.get("result") and not any(
                    f["kind"] == "final" for f in rejected["files"]
                )


def technical_evidence(client, scope, proof, snapshot, out):
    """Check evidence created by the live website and child handlers."""
    assert proof["workflow_id"] and not proof["confirmations"] and not proof["tickets"]
    trace = client.call("service.trace", **scope, request_id=proof["request_id"])
    save(out / "trace-with-technical-proofs.json", trace)
    assert trace["workflows"] == [proof["workflow_id"]]
    submitted = [
        json.loads(line) for line in (out / "responses.ndjson").read_text().splitlines()
    ]
    feedback = trace["feedback"]
    note = "识别编号时先查前导零"
    (advice,) = [row for row in submitted if row["answer"].get("suggestion") == note]
    digest = hashlib.sha256(json.dumps(note, ensure_ascii=False).encode()).hexdigest()
    assert any(
        row["interaction_id"] == advice["interaction_id"]
        and row["digest"] == digest
        and row["workflows"] == trace["workflows"]
        for row in feedback.values()
    )
    calls = trace["children"]
    assert len(calls) == len({ch["call_id"] for ch in calls})
    assert all(ch["adopted"] and ch["request"]["status"] == "completed" for ch in calls)
    assert {ch["request"]["service"] for ch in calls} == {
        "software-development." + k for k in DEPENDENCIES
    }
    assert all(
        not ch["request"]["workflows"] and not ch["request"]["ticket"] for ch in calls
    )
    seen = []
    for row in snapshot["progress"]["findings"]:
        if row.get("cases"):
            assert row["cleanup"]["status"] == "released"
            seen.append(row)

    def verified(check):
        # A prototype and its independent review must belong to one revision.
        # A changed sample can produce the same total after a collision.
        pairs = defaultdict(list)
        for item in seen:
            if check(item):
                pairs[item["question_id"], item["model_revision"]].append(item)
        evidence = [
            rows[-1]
            for rows in pairs.values()
            if len({row["activity"] for row in rows}) >= 2
            and all(row["cases"] == rows[0]["cases"] for row in rows)
        ]
        assert evidence and len({e["question_id"] for e in evidence}) == 1, pairs
        return max(evidence, key=lambda item: item["model_revision"])

    expected_groups = {
        "groups": {
            row["area"]: int(row["quantity"])
            for row in csv.DictReader(io.StringIO(PROBE))
        }
    }

    numeric = verified(
        lambda x: (
            x["conclusion"] == "refuted"
            and any(
                case["actual"] == {"groups": {"7": 5}}
                and case["expected"] == expected_groups
                and case["passed"] is False
                for case in x["cases"]
            )
        )
    )
    text = verified(
        lambda x: (
            x["conclusion"] == "supported"
            and any(
                case["actual"] == case["expected"] == expected_groups
                and case["passed"] is True
                for case in x["cases"]
            )
            and {"status": "needs_input"} in [case["actual"] for case in x["cases"]]
        )
    )
    assert (
        numeric["model_revision"] < text["model_revision"]
        and numeric["question_id"] == text["question_id"]
    )
    assert not snapshot["progress"]["open_questions"]
    report = {
        "request_id": proof["request_id"],
        "workflow_id": proof["workflow_id"],
        "branches": len(calls),
        "numeric": numeric,
        "text": text,
        "interactions": [row["interaction_id"] for row in submitted],
        "feedback_source": list(feedback),
    }
    save(out / "technical-evidence.json", report)
    print(
        json.dumps(
            {
                "verified": True,
                "branches": len(calls),
                "revisions": [numeric["model_revision"], text["model_revision"]],
            }
        )
    )


def replay_closed(client, scope, snapshot, out):
    decisions = snapshot["decisions"]
    assert decisions
    replayed = []
    for d in decisions:
        live = snapshot.get("interaction")
        if live and live["interaction_id"] == d["interaction_id"]:
            continue
        with visit_as(client, scope, d["role"]) as person:
            try:
                person.rpc(
                    "respond",
                    request_id=snapshot["request_id"],
                    interaction_id=d["interaction_id"],
                    revision=d["revision"],
                    action=d["action"],
                    answer={"input": "旧答复，不能推进当前版本"},
                    sha256=d["sha256"],
                    command_id=uid(),
                )
            except ValueError as exc:
                assert exc.args[0]["data"]["code"] == "interaction_closed", exc
                replayed.append(d["interaction_id"])
            else:
                raise AssertionError("A closed decision was accepted twice")
    assert replayed
    save(out / "closed-interactions.json", replayed)
    print("Rejected closed interactions", len(replayed))


def repair_format(client, proof, snapshot, out, retry_turn=None):
    """Local operator correction only. Never synthesize content or a signature."""
    assert snapshot["status"] == "running" and not snapshot.get("interaction")
    local = load(out.parent / "source.json")
    assert snapshot["project_id"] == local["project_id"]
    workflow = client.call("query.workflow_instance", **local, id=proof["workflow_id"])
    runtime = workflow["runtime"]
    assert (
        runtime["owner_id"] == snapshot["request_id"]
        and not runtime["cancel_requested"]
    )
    (step,) = [s for s in runtime["steps"] if s["status"] == "failed"]
    failure = step["failure"]
    if failure["code"] == "blocked":
        prefix = "规范结构检查未通过: "
        assert failure["message"].startswith(prefix)
        validation = json.loads(failure["message"].removeprefix(prefix))
        assert (
            validation["checker"] == "spec-primitives/v1"
            and validation["structure_valid"] is False
        )
        assert validation["format_schema_error"]["code"] in (
            "schema_validation",
            "required",
        )
        assert validation["delivery_ref"] in {
            output.get("delivery_ref")
            for step_def in runtime["plan"]["document"]["steps"]
            if step_def["key"] == step["step"]
            for output in step_def["outputs"].values()
        }
    else:
        assert failure["code"] == "output_invalid"
    assert step["failure"]["effect"] == "applied" and not step["outputs"]
    assert step["turn_id"] and step["turn_id"] == step["failure"]["source_ref"]
    assert any(
        p["key"] == step["step"] and p["executor"]["type"] == "agent"
        for p in runtime["plan"]["document"]["steps"]
    )
    method = "workflow.step.input"
    suffix = ""
    if retry_turn is not None:
        # Text-only Agents may have no sealed workspace to continue. A new
        # attempt is an explicit, separate operator command on the failed turn.
        assert retry_turn == step["turn_id"]
        session = client.call("query.session", **local, id=step["session_id"], limit=5)
        assert not session["active_turn"] and session["executions"]
        assert session["turns"][0]["id"] == retry_turn
        assert all(e["writer_revoked"] for e in session["executions"])
        method = "workflow.step.retry"
        suffix = "-retry"
    path = out / ("internal-format-" + step["turn_id"] + suffix + ".json")
    assert not path.exists()
    attempts = (load(p) for p in out.glob("internal-format-*.json"))
    assert sum("receipt" in a or "refusal" not in a for a in attempts) < 3
    reminder = "原交付未被接纳。请读取该轮拒收原因和原有草稿，保持业务证据、权限和范围不变，严格按本步骤声明的格式修正。只返回一个 JSON 封套，status、summary、outputs 为同级字段，summary 必须给出该次工作的实际摘要。不得以格式补正代替任何核对、签署或采纳。"
    if step["step"] == "review":
        reminder += (
            "交付独立复核报告不等于批准草稿。核对工作完成用 completed，问题据实写入 outputs.result.missing，每项含 id、topic、issue 和 impact。"
            "按交付规范给出六类 checks、counterexamples 及其他全部必填字段。每项精简，保留依据，不重复粘贴旧稿或重复输出封套。"
            "只有实际遇到未解决的技术故障才用 needs_manager，并且要在顶层附加 recovery 对象，含 diagnosis 与 attempted_actions（实际尝试的非空字符串数组）。"
            "检查唯一封套的末尾 JSON 闭合，不附加解释。"
        )
    if step["step"] in ("outline", "definition"):
        reminder += (
            "格式依据为 SDK team-definition 和本步骤输出规范。blueprint 仅有 domain、正整数 revision、mode（team 或 light）、items。"
            "items 对 D01 到 D12 各组逐项独立给出 id（D加两位数字、英文句点、小写英文标识）、title、owner、method、evidence、acceptance、links、refs 八个字段。"
            "前六个是非空字符串，后两项是字符串数组，引用已有定义，不适用须说明理由且引用留空。"
            "method 仅选 reference、configuration、skill、workflow、domain、platform、na，未决项不能送签。"
            "核对当前 model_revision、权限和来源，保持原文证据。"
            "negative 的 expected 须为空对象。委托研发时 reason 必须取自 contract.exceptions 中可逐字对外返回的错误码或短语。禁止转交原件、内部编号和留验材料。正例、留验和首单 expected 必须含所有 result_fields，动态文件号用真实文件内容的 $sha256 校验。"
            "spec.lint 只传 delivery_ref、value 两个顶级字段，delivery_ref 必须为本步骤声明的完整交付引用，value 传本步交付对象，不用字符串或外层封套。"
        )
    if step["step"] == "definition":
        reminder += (
            "按 domain-onboarding.onboarding_definition:7 自检，顶层 summary 和 outputs.result.summary 都必填，不能相互替代。"
            "outputs.result 应覆盖 summary、acceptance、blueprint、capabilities、changes、complete、contract、coverage、deliveries、delivery_route、model_revision、objects、open、resolutions、roles、verification、workflows，新建不写 extension。"
            "必须原样保留输入 draft 的 blueprint、contract（含 exceptions 和 facts）、verification（含 cases）、changes、model_revision、delivery_route 以及已有 extension。"
            "复核缺口只按实际问答和来源在 resolutions 与 coverage 中逐项处理，若需改变评审稿，交回原流程重审。保持审批要求，检查全部 JSON 闭合。"
        )
    params = dict(
        **local,
        target=proof["workflow_id"],
        command_id=uid(),
        expected_revision=workflow["record"]["revision"],
        payload={
            "step": step["step"],
            "execution_id": step["id"],
            ("reason" if retry_turn is not None else "input"): reminder,
            "plan_revision_id": runtime["active_plan_revision_id"],
            "control_version": runtime["control_version"],
            "expected_step_revision": workflow["step_revisions"][step["id"]],
        },
    )
    event = {
        "actor": "isolated Host operator",
        "method": method,
        "params": params,
        "failure": step["failure"],
    }
    save(path, event)
    try:
        event["receipt"] = client.call(method, **params)
    except RuntimeError as err:
        event["refusal"] = str(err)
        raise
    finally:
        save(path, event)
    print("Internal format correction registered", step["step"], method)


def public_rejections(data, internal_ids):
    """The trial checks literal fragments of the public error message."""
    if data["delivery_route"] != "delegated":
        return True
    public = data["contract"].get("exceptions")
    if not isinstance(public, str) or any(key in public for key in internal_ids):
        return False
    for case in data["verification"]["cases"]:
        if case["kind"] == "negative":
            reason = case.get("reason")
            if (
                not isinstance(reason, str)
                or not reason.strip()
                or reason not in public
            ):
                return False
    return True


def source_preflight(client, proof, gate, out):
    """A stopped, already merged delivery can move main without signing H2.

    Only a new review on the same request may propose that exact successor.
    The cancelled report is provenance for the Git base, never acceptance.
    """
    baseline = gate["data"]["contract"]["baseline_commit"]
    original = load(out / "submission.json")["request"]
    root = out.parent.parent
    if not re.fullmatch("[0-9a-f]{40}", baseline):
        return False
    repo = root / "loopback/trial.git"
    main = subprocess.check_output(
        ["git", "-C", repo, "rev-parse", "refs/heads/main"], text=True
    ).strip()
    if main != baseline:
        return False
    if baseline in original:
        return True
    source = load(root / "lifecycle/source.json")["project_id"]
    items = client.call(
        "query.workflow_delegation", project_id=source, root=proof["workflow_id"]
    )["items"]
    if not items:
        return False
    prior = max(
        (item["value"] for item in items), key=lambda t: t["request"]["revision"]
    )
    request = prior["request"]
    report = prior.get("report") or {}
    package = report.get("package") or {}
    parent = subprocess.check_output(
        ["git", "-C", repo, "rev-parse", main + "^1"], text=True
    ).strip()
    return (
        parent in original
        and prior["source"] == source
        and prior["root"] == proof["workflow_id"]
        and prior["status"] == "cancelled"
        and prior.get("service_stop") is True
        and prior.get("accepted_at") is None
        and prior["source_basis"]["output_id"] != gate["output"]
        and prior["service_baseline"] == parent
        and prior["source_basis"]["contract"]["baseline_commit"] == parent
        and request["entry"] == "sdk.domain-package.v2"
        and request["destination"] == load(root / "target.json")["project_id"]
        and report.get("status") == "completed"
        and report["root"] == prior["target_root"]
        and package.get("commit") == main
        and package["request_revision"] == request["revision"]
        and package["signature"]["status"] == "trusted"
    )


def _normalize_prose_ws(raw: str) -> str:
    def is_cjk(ch: str) -> bool:
        code = ord(ch)
        return (
            0x3000 <= code <= 0x303F
            or 0x3400 <= code <= 0x4DBF
            or 0x4E00 <= code <= 0x9FFF
            or 0xF900 <= code <= 0xFAFF
            or 0xFF00 <= code <= 0xFFEF
        )

    lines = []
    for line in raw.replace("\r\n", "\n").split("\n"):
        trimmed = line.strip()
        out = []
        pending_space = False
        last_ch = None
        for ch in trimmed:
            if ch.isspace():
                pending_space = bool(out)
                continue
            if pending_space:
                if not ((last_ch is not None and is_cjk(last_ch)) or is_cjk(ch)):
                    out.append(" ")
                pending_space = False
            out.append(ch)
            last_ch = ch
        lines.append("".join(out))
    return "\n".join(lines)


def _draft_field_matches(draft, signed, key: str, prose_ok: bool = False) -> bool:
    if draft == signed:
        return True
    if isinstance(draft, str) and isinstance(signed, str) and prose_ok:
        return _normalize_prose_ws(draft) == _normalize_prose_ws(signed)
    if isinstance(draft, list) and isinstance(signed, list):
        return len(draft) == len(signed) and all(
            _draft_field_matches(a, b, key, prose_ok) for a, b in zip(draft, signed)
        )
    if isinstance(draft, dict) and isinstance(signed, dict):
        if set(draft) != set(signed):
            return False
        strict = {
            "service",
            "version",
            "business_id",
            "frontend",
            "delivery_modes",
            "service_schema",
            "requires_rpc",
            "exceptions",
            "baseline_commit",
            "package_dir",
            "mode",
            "revision",
            "id",
            "method",
            "links",
            "refs",
            "verification",
            "extension",
            "model_revision",
            "delivery_route",
        }
        prose = {
            "facts",
            "changes",
            "summary",
            "title",
            "rules",
            "boundaries",
            "inputs",
            "outputs",
            "notes",
            "acceptance",
            "evidence",
            "name",
            "question",
            "answer",
            "reference",
        }
        for k in draft:
            child_prose = False if k in strict else (True if k in prose else prose_ok)
            if not _draft_field_matches(draft[k], signed[k], k, child_prose):
                return False
        return True
    return False


def preflight_h1(client, proof, release, out):
    """Private audit of submitted evidence only. No answer, grant or task edits."""
    local = load(out.parent / "source.json")
    workflow = client.call("query.workflow_instance", **local, id=proof["workflow_id"])
    (gate,) = [
        d
        for d in release["decisions"]
        if d["kind"] == "definition" and not d["invalidated"] and not d["withdrawn"]
    ]
    (s,) = [s for s in workflow["runtime"]["steps"] if s["id"] == gate["execution_id"]]
    draft = s["inputs"]["draft"]
    data = gate["data"]
    # Match this run's private identifiers, not the format of a business code.
    internal_ids = {proof["request_id"], proof["workflow_id"], gate["execution_id"]}
    responses = out / "responses.ndjson"
    if responses.exists():
        internal_ids.update(
            json.loads(line)["interaction_id"]
            for line in responses.read_text().splitlines()
        )
    v = data["verification"]
    contract = data["contract"]
    fields = v["result_fields"]
    pilot = v["pilot"]
    schema = contract.get("service_schema", {})
    kinds = {case["kind"] for case in v["cases"]}
    expected_kinds = (
        {"positive", "negative", "holdout"}
        if out.name in ("A", "C")
        else {"positive", "negative", "holdout", "regression"}
    )
    cases = v["cases"]
    extension = data.get("extension")
    current = (
        set(extension["added"]) | set(extension["changed"])
        if extension is not None
        else None
    )
    methods = {
        item["method"]
        for item in data["blueprint"]["items"]
        if current is None or item["id"] in current
    }
    checks = {
        "separate_evaluation": gate["audit"]["ready"]
        and data["complete"]
        and not data["open"],
        "frozen_evidence": all(
            _draft_field_matches(draft.get(k), data.get(k), k, prose_ok=(k == "changes"))
            for k in (
                "blueprint",
                "contract",
                "model_revision",
                "changes",
                "delivery_route",
                "verification",
                "extension",
            )
        ),
        "independent_identity": all(
            contract[k] == v[k] for k in ("service", "version", "business_id")
        ),
        "handover": pilot["source"] == "site"
        and pilot["subject"] == "pilot"
        and not pilot.get("organization")
        and pilot["ttl_seconds"] == 3600,
        "delegated": data["delivery_route"] == "delegated"
        and contract["frontend"] == "headless"
        and contract["delivery_modes"] == ["none"],
        "implementation": "domain" in methods and "platform" not in methods,
        "no_extra_rpc": not contract.get("requires_rpc"),
        "no_extra_access": not any(
            schema.get(key)
            for key in (
                "materials",
                "dependencies",
                "operations",
                "resources",
                "min_files",
                "max_files",
            )
        ),
        "entry": contract["service"]
        == TARGET + (".count" if out.name == "D" else ".summarize")
        and contract["version"] == 1,
        "identity": data["blueprint"]["domain"] == TARGET
        and contract["business_id"]
        == ("record-count" if out.name == "D" else BUSINESS),
        "source": source_preflight(client, proof, gate, out),
        "case_types": expected_kinds <= kinds,
        "unique_inputs": len(cases)
        == len(
            {
                json.dumps([case.get("entry"), case["input"]], sort_keys=True)
                for case in cases
            }
        ),
        "negative": all(
            case["expected"] == {} and bool(case.get("reason"))
            for case in cases
            if case["kind"] == "negative"
        ),
        "public_rejections": public_rejections(data, internal_ids),
        "positive": all(
            all(
                case["expected"].get(k) is not None
                for k in case.get("entry", {}).get("result_fields", fields)
            )
            for case in cases
            if case["kind"] != "negative"
        ),
        "pilot_fields": all(
            v["first"]["expected"].get(key) is not None for key in fields
        ),
    }
    if out.name != "D":
        checks["first_sample"] = v["first"]["input"][
            "csv"
        ].strip() == ROWS.strip() and v["first"]["expected"].get("rows") == expected(
            ROWS, 0 if out.name in ("A", "C") else 6
        )
    prefix = "signed-recheck-" if gate["signed"] else "preflight-"
    path = out / (prefix + gate["output"] + ".json")
    save(
        path,
        {
            "checks": checks,
            "case_count": len(cases),
            "output": gate["output"],
            "proof": proof["workflow_id"],
        },
    )
    print(json.dumps(checks))
    if not all(checks.values()):
        raise AssertionError([k for k, v in checks.items() if not v])


def run(args):
    os.umask(0o077)
    root, client = check_root(args.engineering_root)
    stage = root / "lifecycle"
    stage.mkdir(exist_ok=True)
    if args.action == "prepare":
        return prepare(root, client, args.archive)
    name = args.action if args.action in ("A", "B", "C", "D") else args.case
    out = stage / name
    out.mkdir(exist_ok=True)
    scope = load(stage / "scope.json")
    if args.action in ("A", "B", "C", "D"):
        return submit(root, client, scope, name, out)
    rid = load(out / "request.json")["request_id"]
    proof, release = audit(client, scope, rid, out)
    with visit_as(client, scope) as applicant:
        snapshot = applicant.rpc("get", request_id=rid)
        save(out / "snapshot.json", snapshot)
        if args.action == "cancel":
            visit(applicant, out / "cancel", id=rid, action="cancel")
            result = wait(applicant, rid, ["cancelled"], timeout=120)
            save(out / "cancelled.json", result)
            assert not result.get("interaction")
        elif args.action == "status":
            print(
                json.dumps(
                    {
                        "proof": proof,
                        "status": snapshot["status"],
                        "interaction": snapshot.get("interaction"),
                        "progress": snapshot.get("progress"),
                        "error": snapshot.get("error"),
                    },
                    ensure_ascii=False,
                )
            )
        elif args.action == "preflight":
            preflight_h1(client, proof, release, out)
        elif args.action == "replay":
            replay_closed(client, scope, snapshot, out)
        elif args.action == "repair-format":
            repair_format(client, proof, snapshot, out, args.retry_turn)
        elif args.action == "technical":
            technical_evidence(client, scope, proof, snapshot, out)
        elif args.action == "respond":
            if args.choice == "approve" and any(
                gate["kind"] == "definition"
                and gate["status"] == "waiting_confirmation"
                and not (gate["signed"] or gate["withdrawn"] or gate["invalidated"])
                for gate in release["decisions"]
            ):
                preflight_h1(client, proof, release, out)
            respond(args, client, scope, snapshot, out)
        elif args.action == "authorize":
            assert proof and "definition" in proof["confirmations"]
            h1 = proof["confirmations"]["definition"]
            assert not any(item["definition"] == h1 for item in proof["tickets"])
            assert not any(
                d["authorization"]
                for d in release["decisions"]
                if d["kind"] == "definition"
                and d["confirmation_id"] == h1
                and d.get("authorization")
            )
            assert snapshot["status"] == "running" and not snapshot.get("interaction")
            assert snapshot["progress"]["stage"] == "等待运营方配置正式研发授权范围"
            services = [IMPLEMENTATION[1 if name == "B" else 0], IMPLEMENTATION[2]]
            bindings = dependency(
                client, scope, load(root / "target.json")["project_id"], services
            )
            save(
                out / ("bindings-" + h1 + ".json"),
                {"definition": h1, "bindings": bindings},
            )
        elif args.action in ("pilot", "verify"):
            pilot(client, scope, proof, release, out, name, args.action == "verify")
        elif args.action == "draft":
            i = snapshot["interaction"]
            with visit_as(client, scope, i["role"]) as person:
                f = next(
                    f for f in snapshot["files"] if f["file_id"] == i["data"]["file_id"]
                )
                with person.stream(
                    "file", request_id=rid, file_id=f["file_id"], revision=f["revision"]
                ) as stream:
                    body = stream.read()
                assert (
                    hashlib.sha256(body).hexdigest()
                    == f["sha256"]
                    == i["data"]["sha256"]
                )
                save(out / ("review-" + f["sha256"] + ".json"), json.loads(body))
                print(f["sha256"])


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--engineering-root", type=Path, required=True)
    parser.add_argument("--archive", type=Path)
    parser.add_argument(
        "--action",
        required=True,
        choices=[
            "prepare",
            "A",
            "B",
            "C",
            "D",
            "status",
            "draft",
            "technical",
            "preflight",
            "replay",
            "repair-format",
            "respond",
            "authorize",
            "cancel",
            "pilot",
            "verify",
        ],
    )
    parser.add_argument("--case", choices=["A", "B", "C", "D"], default="A")
    parser.add_argument(
        "--choice", choices=["answer", "approve", "return"], default="answer"
    )
    parser.add_argument(
        "--intent", choices=["supplement", "change_requirements"], default="supplement"
    )
    parser.add_argument("--note")
    parser.add_argument("--retest", help="H2 public counterexample JSON file")
    parser.add_argument("--suggestion")
    parser.add_argument("--sha256")
    parser.add_argument("--interaction")
    parser.add_argument("--retry-turn", help="Explicitly retry this failed format turn")
    parser.add_argument("--file", action="append", default=[], type=Path)
    run(parser.parse_args())
