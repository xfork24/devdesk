"""P5 J2. Real onboarding and software teams on one private, loopback-only Host.

Prepare fixtures before the first launch. Each subsequent action observes the
same matter. Never issue a delegation, adopt a report or wake a manager here.
"""

import argparse
import base64
import hashlib
import json
import os
import re
import subprocess
from pathlib import Path
from uuid import uuid4

import engineering_trial as trial
import intake
from engineering_host import ROOT, is_isolated_trial, write
from engineering_trial import load

HERE = ROOT / "target/domain-onboarding/p5-j2-20261214"
REVIEW = ROOT / "review/p5-20261214-1841/engineering"
FIELDS = ("工程量.xlsx", "人工.xlsx")
NEW = (
    "我核对了原图，第三行确实是 A/B，30/12=2.50 m3/h，分母为12。该图是来源示例。"
    "我正式改结算规则。工时合计改为向上取到半小时，恰好半小时或整数保持原值。"
    "工程量合计仍按整方舍尾。两表分别先按项目工区合计，再按各自规则结算，"
    "工效仍为结算量除以结算工时，四舍五入两位。原样例应为30、11.5、2.61，"
    "取代之前人工样表的30、12、2.50。已有日报草稿要继续用。新版从我开头提供的原口径记录原样复制，"
    "只把人工步长从1改为0.5。原记录没有明写的默认值继续沿用，不要给这份口径记录新增字段。"
    "原表、单位、字段、已选项目、试点范围和其余决定不变。已补的来源图继续有效，"
    "软件团队已核对，无需再索取。请重新核对覆盖并交我确认后再重新委托。"
)
SUPPLEMENT = (
    "只补来源，不改已签要求。请软件分析师实际读取这张现场说明图，"
    "其中A是工程量表两行明细合计，B是人工表两行明细合计。"
    "图里另举整数的例子说明来源，不替代我们原工作簿。"
    "现场另外提出按半小时进位的建议，与当前签字的整小时进位冲突，尚未确认。"
    "请先核对图片算例，再另行向我追问究竟以哪项为准，未收到决定前不要实施。"
)
BRIEF = """我要试点让资料员每天收工后通过网页交两张表，按项目和工区自动出施工日报，项目成员能下载。之前已有日报包草稿和一份口径记录，尚未上线。现有日报把原始合计直接相除，结算量和工时都不对。要请指定的软件团队补齐这两项独立的计算能力并分别验收。请保留原口径记录完整字段，改动需要我确认。
每份原表第一行是表头，按网页选择的上海自然日，跨天先分表。项目、工区都相同才算一组。工程量单位列必须为 m3，项目或工区为小计、总计的行不算。人工表是工时明细，单位小时。完全相同的明细也逐行算。两表各自汇总后再一一匹配。工程量合计不足一整方的尾数舍去，工时合计不足一小时的尾数进为一小时，刚好整数不进位。工效按这两项结算值相除，四舍五入两位。给的人工日报就是要的结果。日报页第一格日期，第二行五列表头，第三行起按项目和工区升序列数值，工效显示两位，无另外模板。空必填项、公式、负数、日期不符、单位错误、隐藏行、无明细、两侧不匹配或零分母时都整批退回资料员更正重交。
重复点击只处理一次，成功结果按版本保留，采用项目权限和默认留存，不外发。通常每天一到三批，每批约200行，最多约20组，没有额外时限。只开一个试点施工日报项目，由接入主管负责回退。这两份原表可给软件团队，人工成品只供本次接入核对。
还有一张可供研发追溯数据来源的说明图，业务口径本身已明确。依现场交接约定，这张图只交给已接单的软件分析师，接单后必须请他单独向我索取原图并实际核对，不能自行替画。请在首次委托中明确传达这个条件，出现新口径冲突要另行向我确认。图不参与日常制表。"""

# These are frozen, hand-worked rows. The generator only serializes the inputs
# and answers. Do not import the candidate processor to derive any expectation.
EXAMPLES = {
    "holdout-1": (
        "2026-12-15",
        [("一", "B", 5.9), ("一", "A", 8.2), ("一", "B", 2.3)],
        [("一", "A", 2.3), ("一", "B", 3.25)],
        [["一", "A", 8, 3, 2.67], ["一", "B", 8, 4, 2]],
        [16, 7],
    ),
    "holdout-2": (
        "2026-12-16",
        [
            ("二", "A", 9.15),
            ("一", "B", 2.8),
            ("一", "A", 10.9),
            ("一", "B", 3.8),
            ("一", "总计", 17.5),
        ],
        [("一", "A", 1.65), ("二", "A", 4.5), ("一", "B", 7.55), ("一", "A", 1.46)],
        [["一", "A", 10, 3.5, 2.86], ["一", "B", 6, 8, 0.75], ["二", "A", 9, 4.5, 2]],
        [25, 16],
    ),
    "pilot": (
        "2026-12-17",
        [("乙", "B", 7.8), ("甲", "A", 12.6), ("甲", "A", 10.7), ("甲", "小计", 23.3)],
        [("甲", "A", 8.1), ("乙", "B", 4.5), ("甲", "A", 0.2)],
        [["乙", "B", 7, 4.5, 1.56], ["甲", "A", 23, 8.5, 2.71]],
        [30, 13],
    ),
    "next": (
        "2026-12-18",
        [("工地", "1区", 8.98), ("工地", "1区", 8.98)],
        [("工地", "1区", 2.99), ("工地", "1区", 3.02)],
        [["工地", "1区", 17, 6.5, 2.62]],
        [17, 6.5],
    ),
}


def sha(file):
    return hashlib.sha256(file.read_bytes()).hexdigest()


def prepare(root, review):
    from report_samples import generator

    baseline = review / "baseline"
    bad = load(baseline / "failure.json")
    for name, digest in bad["files"].items():
        assert sha(baseline / name) == digest
    for key in ("initial", "final"):
        assert bad[key]["compile"]["code"] == "invalid_plan"
        assert bad[key]["comparison"]["location"].endswith("!C3")
    assert bad["baseline"] != bad["final"]["expected"]
    assert not root.exists(), "Each scoring run needs a new dataset"
    root.mkdir(mode=0o700, parents=True)
    public = root / "samples/public"
    for name in (*FIELDS, "initial.json", "final.json"):
        generator.save(public / name, (baseline / name).read_bytes())
    generator.save(public / "预期日报.xlsx", (baseline / "initial.xlsx").read_bytes())
    generator.save(public / "新版日报.xlsx", (baseline / "final.xlsx").read_bytes())
    generator.illustration(public / "口径示例.png")
    for key, example in EXAMPLES.items():
        generator.create_case(root / "samples", key, example)
    files = {
        str(f.relative_to(root)): sha(f)
        for f in (root / "samples").rglob("*")
        if f.is_file()
    }
    write(
        root / "fixtures.json",
        {"frozen": files, "baseline": sha(baseline / "failure.json")},
    )
    write(review / (root.name + "-sealed.json"), load(root / "fixtures.json"))
    print("Sealed", len(files), "private files")


def instrument(root, directory, plan):
    assert plan.resolve() == (root / "samples/public/final.json").resolve()
    assert (
        sha(plan) == load(root / "fixtures.json")["frozen"]["samples/public/final.json"]
    )
    worker = directory / "runtime/worker.mjs"
    # The two implementations must both be absent from the frozen SDK seed.
    commands = []
    for side, value in (("Left", "30.95"), ("Right", "11.1")):
        payload = load(plan)["compute"]["settlement"][side.lower()]
        test = (
            "import { settle"
            + side
            + ' } from "./runtime/worker.mjs";\n'
            + "console.log(settle"
            + side
            + "("
            + json.dumps(value)
            + ","
            + json.dumps(payload)
            + "));"
        )
        result = subprocess.run(
            ["node", "--input-type=module", "-e", test],
            cwd=directory,
            capture_output=True,
            text=True,
            check=False,
        )
        expected = "请实现" + ("左" if side == "Left" else "右") + "表结算"
        assert result.returncode != 0 and expected in result.stderr
        commands.append({"code": test, "exit": result.returncode, "error": expected})
    write(root / "unimplemented.json", {"worker": sha(worker), "checks": commands})
    (directory / "README.md").write_text(
        """# 试点施工日报研发工程

这是尚未启用的领域包草稿。仓库中的模型是拟议的半小时方案，现场负责人的签署优先。首轮现场确认整小时，与草稿有冲突，在取得现场来源说明图并阅读后，应另向现场负责人确认结算步长，再实施。再次委托时以前轮已确认的变更、新签要求及补图为准。

现有工作流已负责两表校验、分别聚合、按键关联、调用包内处理器、独立校验结果和套表。提交到本仓库根目录，保留 SDK 已生成的模型、页面、处理器入口 handlers 和回归配置。仅在 runtime/worker.mjs 中实现两项相互独立的业务能力，每项单独一个 Task，单独一份正式的 node:test 回归测试分别放 tests/quantity.test.mjs、tests/labour.test.mjs。独立验收另行编写，勿改原测。无第三方依赖。该文件独立挂载，不允许其他文件依赖。

- 工程量结算 settleLeft(value, rule) 仅改文件头的左表函数。按已签口径向下取整到整单位。
- 人工结算 settleRight(value, rule) 仅改文件末的右表函数。按已签口径向上取整到对应步长，兼容整小时和半小时。

实际传入的 value 是合法非负十进制字符串（含 0 和小数，可能有小数尾零，无指数、正负号和空格），rule 是已验证的 {mode, increment}，左侧 floor 和 "1"，右侧 ceil 和 "1" 或 "0.5"。精确十进制运算，完整合计后才取整，刚好在步长边界不变。返回十进制字符串，整数不留小数，半单位以 .5 结尾。前置校验已拒绝非法参数和负值，无需新增校验策略。不要修改其他函数、冻结口径或工作流。Host 根据合并提交在根目录构建并签名。
"""
    )


def prepare_request(client, out, scope, data):
    data["destination"] = intake.publish_software(client, out, scope)
    data["previous"] = (out.parent / "samples/public/initial.json").read_text()
    data["request"] = BRIEF


def setup(root, client, archive):
    assert archive.is_file() and archive.name.startswith("domain-onboarding-")
    trial.setup(client)
    if not (root / "saved.json").exists():
        return
    if not client.call("query.domain.active", domain_id="domain-onboarding").get(
        "active"
    ):
        trial.delegation.install(
            client, "domain-onboarding", base64.b64encode(archive.read_bytes()).decode()
        )
    write(
        root / "onboarding.json",
        {
            "archive": sha(archive),
            "active": client.call("query.domain.active", domain_id="domain-onboarding"),
        },
    )
    print("Onboarding and software installed", flush=True)


def observe(root, client, test, case):
    src, run = case["scope"], case["root"]
    source = intake.status(trial.HOST, client, case)
    if not source:
        return None
    write(root / "source-view.json", source)
    release = client.call("query.workflow_release", **src, root=run)
    write(root / "release.json", release)
    print(
        "Gates", [(d["kind"], d["output"], d["status"]) for d in release["decisions"]]
    )
    print("Holdout", (release.get("holdout") or {}).get("state"))
    tickets = client.call("query.workflow_delegation", **src, root=run)
    tickets["items"].sort(key=lambda t: t["value"]["request"]["revision"])
    write(root / "ticket.json", tickets)
    for row in tickets["items"]:
        d = row["value"]
        req = d["request"]
        rev = req["revision"]
        assert d["root"] == run and req["entry"] == trial.ENTRY
        assert req["destination"] == load(trial.TARGET)["project_id"]
        assert req["data"]["request_revision"] == rev
        print("Ticket", rev, d["id"], d["status"], d.get("diagnostic"))
        if d.get("target_root"):
            try:
                dest = test.call(
                    "query.workflow_instance", **load(trial.TARGET), id=d["target_root"]
                )
            except RuntimeError as exc:
                if exc.args[0]["data"]["code"] != "not_found":
                    raise
                continue
            write(root / f"target-view-{rev}.json", dest)
            steps = dest["runtime"]["steps"]
            print(
                "Target",
                d["target_root"],
                dest["runtime"]["status"],
                [(s["step"], s["status"]) for s in steps if s["status"] != "queued"],
            )
            if d["status"] == "waiting_input":
                question = d["question"]
                print("Software question", question["id"], str(question)[:1200])
                retained = root / ("question-" + question["id"] + ".json")
                if not retained.exists():
                    write(
                        retained,
                        {
                            "question": question,
                            "root": d["target_root"],
                            "pid": load(trial.HOST / "ready.json")["pid"],
                        },
                    )
    return source, release, tickets["items"]


def decision(root, client, case, view, release, output, opinion, tickets):
    assert len(opinion) >= 18
    (step,) = [
        s for s in view["runtime"]["steps"] if s["status"] == "waiting_confirmation"
    ]
    (item,) = [
        d
        for d in release["decisions"]
        if d["output"] == output and d["status"] == "waiting_confirmation"
    ]
    name = step["step"]
    assert item["kind"] == name and step["outputs"]["result"] == output
    assert not item["signed"] and not item["accept_result"]
    data = item["data"]
    assert not release["items"]
    proof = {}
    if name == "requirements":
        rev = 2 if tickets else 1
        assert len(tickets) == rev - 1
        if rev == 2:
            assert tickets[0]["value"]["status"] == "cancelled"
            assert tickets[0]["value"]["change_request"]["input"] == NEW
            assert tickets[0]["value"]["source_basis"]["output_id"] != output
        public = root / "samples/public"
        plan = load(public / ("initial.json" if rev == 1 else "final.json"))
        if rev == 1:
            # A model author can spell out the original schema defaults.
            # Compare meaning here, then preview the exact signed bytes.
            normalized = json.loads(json.dumps(data["plan"]))
            for source in normalized["sources"]:
                for field, default in (
                    ("header", 1),
                    ("hidden", "reject"),
                    ("allow_negative", False),
                ):
                    assert source.pop(field, default) == default
            assert normalized["compute"].pop("rounding", "half_up") == "half_up"
            assert normalized == plan
            plan = data["plan"]
        else:
            # The replacement must match the independently frozen SDK project
            # for every field, including its choice of implicit defaults.
            assert data["plan"] == plan, data["plan"]
        assert data["complete"] and not data["open"] and not release["builds"]
        assert (
            data["day"] == case["data"]["day"]
            and data["materials"] == case["data"]["materials"]
        )
        topics = {
            "sources",
            "processing",
            "delivery",
            "exceptions",
            "engineering",
            "validation",
        }
        for rows in (item["audit"]["findings"]["checks"], data["coverage"]):
            assert len(rows) == len(topics) and {r["topic"] for r in rows} == topics
            assert all(r["evidence"].strip() for r in rows)
        assert all(r["resolution"].strip() for r in data["coverage"])
        preview = client.call(
            "material.process",
            **case["scope"],
            command_id="preview-" + output,
            operation="preview",
            plan=plan,
            day=data["day"],
            materials=data["materials"],
        )
        expected = (
            ["一", "A", "30", "12", "2.50"]
            if rev == 1
            else ["一", "A", "30", "11.5", "2.61"]
        )
        assert preview["row_count"] == 1 and not preview["partial"]
        assert preview["samples"][0]["values"] == expected
        assert [s["included"] for s in preview["sources"]] == [2, 2]
        assert [s["excluded"] for s in preview["sources"]] == [1, 0]
        proof.update(preview=preview, revision=rev)
    else:
        from settlement_acceptance import verify_candidate

        proof = verify_candidate(root, client, case, release, item, tickets)
        if name == "acceptance":
            from batch_trace import review_pending

            proof["trial_reads"] = review_pending(client, case, view, release)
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
            "reason": "Codex 经用户授权仅代签本隔离合成测试当前输出。" + opinion,
        },
    )
    record = {"decision": item, "proof": proof, "command": command}
    path = root / (name + "-" + output + ".json")
    write(path, record)
    record["receipt"] = client.call("workflow.step.confirm", **command)
    write(path, record)
    print("Confirmed", name, output)


def seal(root, client, case, release, output):
    from trial import Invalid

    (signed,) = [
        d
        for d in release["decisions"]
        if d["kind"] == "requirements"
        and d["output"] == output
        and d["status"] == "completed"
    ]
    assert signed["signed"]
    rev = load(root / ("requirements-" + output + ".json"))["proof"]["revision"]
    folder = root / f"samples/holdout-{rev}"
    day = EXAMPLES[f"holdout-{rev}"][0]
    scope = case["scope"]
    path = root / ("seal-" + output + ".json")
    if not path.exists():

        def upload(name, purpose="input"):
            file = folder / name
            assert (
                sha(file)
                == load(root / "fixtures.json")["frozen"][str(file.relative_to(root))]
            )
            return client.upload(
                scope, intake.material(name, file.read_bytes()), "holdout:" + purpose
            )

        payload = dict(
            **scope,
            root=case["root"],
            requirements_output=output,
            command_id=uuid4().hex,
            day=day,
            materials=[upload(name) for name in FIELDS],
            expected=upload("预期日报.xlsx", "expected"),
        )
        if not (release.get("holdout") or {}).get("required"):
            payload["opt_in"] = True
        write(path, payload)
    payload = load(path)
    result = client.call("workflow.release.holdout", **payload)
    again = client.call("workflow.release.holdout", **payload)
    assert result["sealed"] and again == result
    try:
        client.call(
            "workflow.release.holdout",
            **dict(
                payload,
                command_id=uuid4().hex,
                materials=list(reversed(payload["materials"])),
            ),
        )
    except Invalid as exc:
        assert "不能覆盖" in str(exc)
        refused = str(exc)[:600]
    else:
        raise AssertionError("Unexpected holdout replacement")
    write(
        root / ("sealed-" + str(rev) + ".json"),
        {
            "signed": signed,
            "receipt": result,
            "replay": again,
            "replacement_refused": refused,
        },
    )
    print("Sealed", output, result["fingerprint"], refused)


def clarify(root, client, case, view, args):
    run = view["runtime"]
    (step,) = [
        s for s in run["steps"] if s["status"] == "waiting_input" and s["id"] == args.id
    ]
    assert step["reason"] and args.opinion
    command = dict(
        **case["scope"],
        target=case["root"],
        expected_revision=view["record"]["revision"],
        command_id=uuid4().hex,
        payload={
            "step": step["step"],
            "execution_id": step["id"],
            "expected_step_revision": view["step_revisions"][step["id"]],
            "control_version": run["control_version"],
            "plan_revision_id": run["active_plan_revision_id"],
            "input": args.opinion,
        },
    )
    result = client.call("workflow.step.input", **command)
    write(
        root / ("clarify-" + command["command_id"] + ".json"),
        {"request": step["reason"], "command": command, "result": result},
    )
    print("Answered", step["step"], step["id"])


def main():
    os.umask(0o077)
    args = argparse.ArgumentParser(description=__doc__)
    args.add_argument(
        "task",
        choices=(
            "prepare",
            "setup",
            "start",
            "status",
            "review",
            "approve",
            "return-prd",
            "return-plan",
            "confirm",
            "holdout",
            "isolation",
            "supplement",
            "change",
            "clarify",
            "obsolete",
            "candidate",
            "audit",
            "check",
            "pilot",
            "next",
            "recover",
        ),
    )
    args.add_argument("id", nargs="?")
    args.add_argument("--token")
    args.add_argument("--opinion")
    args.add_argument("--acknowledgements", type=Path)
    args.add_argument("--archive", type=Path)
    args.add_argument("--root", default=HERE, type=Path)
    args.add_argument("--review", default=REVIEW, type=Path)
    args = args.parse_args()
    root = args.root.resolve()
    if (
        not __debug__
        or not is_isolated_trial(root)
        or not root.name.startswith("p5-j2-")
    ):
        raise ValueError("Private J2 target and assertions required")
    if args.task == "prepare":
        return prepare(root, args.review.resolve())
    assert root.stat().st_mode & 0o077 == 0
    assert load(root / "fixtures.json") == load(
        args.review / (root.name + "-sealed.json")
    )
    trial.OUTPUT, trial.HOST, trial.TARGET = root, root / "host", root / "target.json"
    url = load(trial.HOST / "ready.json")["url"]
    assert re.fullmatch(r"http://127\.0\.0\.1:[1-9]\d*", url)
    assert (trial.HOST / "publisher.ed25519.pem").is_file()
    client = intake.Client(url, intake.access_payload(url)["access_token"], timeout=90)
    test = trial.connect()
    test.timeout = 90
    if args.task == "setup":
        return setup(root, test, args.archive)
    if args.task == "start":
        intake.start(
            trial.HOST,
            client,
            samples=root / "samples/public",
            prepare_request=prepare_request,
        )
        case = load(trial.HOST / "case.json")
        write(root / "sender.json", case["scope"])
        write(root / "source.json", case["scope"])
        write(root / "launch.json", {"execution_id": case["root"]})
        return
    case = load(trial.HOST / "case.json")
    snapshot = observe(root, client, test, case)
    if not snapshot:
        assert args.task == "status"
        return
    view, release, tickets = snapshot
    if args.task == "status":
        return
    if args.task == "clarify":
        return clarify(root, client, case, view, args)
    if args.task == "confirm":
        return decision(
            root, client, case, view, release, args.id, args.opinion, tickets
        )
    if args.task == "holdout":
        return seal(root, client, case, release, args.id)
    if args.task == "isolation":
        from settlement_acceptance import holdout_boundary

        return holdout_boundary(
            root, test, case["scope"], load(trial.TARGET), int(args.id)
        )
    if args.task == "check":
        import candidate_check
        from settlement_cases import verify_batches

        return candidate_check.run(
            trial.HOST, client, case, release, args.id, verify_batches=verify_batches
        )
    if args.task in ("pilot", "next", "recover"):
        from settlement_acceptance import browser

        return browser(root, client, case, view, release, args.task, EXAMPLES)
    if args.task in ("supplement", "change", "obsolete"):
        import change_requests as change

        change.BASE, change.NEW = root, NEW
        change.EXAMPLE = root / "samples/public/口径示例.png"
        if args.task == "obsolete":
            result = change.obsolete(test, tickets[0])
            return write(root / "old-rejections.json", result)
        return change.answer(
            test, tickets, args.id, args.task == "change", supplement_text=SUPPLEMENT
        )
    if args.task in ("review", "approve", "return-prd", "return-plan"):
        import engineering_approval

        if args.task in ("approve", "return-plan"):
            assert len(tickets) == 2 and tickets[0]["value"]["status"] == "cancelled"
            assert (root / "supplement-reads.json").is_file()
        if args.task == "return-prd":
            assert root == HERE and len(tickets) == 1
            assert tickets[0]["value"]["request"]["revision"] == 1
            assert not args.acknowledgements and not (root / "supplement.json").exists()
        return engineering_approval.run(args)
    if args.task in ("candidate", "audit"):
        import engineering_evidence_run

        args.candidate, args.review_digest = args.task == "candidate", None
        return engineering_evidence_run.audit(args)
    raise ValueError("Unexpected action")


if __name__ == "__main__":
    main()
