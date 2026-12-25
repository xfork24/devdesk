"""PLAN-3 opt-in probes. Run only against an isolated Host pointed at
$DEVDESK_APPROVAL_PROBE/data on $DEVDESK_APPROVAL_PORT. Consumes Pi model quota.
Use diagnosis setup, diagnosis fault, delivery combined (DEVDESK_PUBLIC_SAMPLE),
queries read, direct prepare and delegated prepare. Inspect each case with status or findings.
Stop this private Host before running the ignored prepare_silent_approval_probe
test for each ready approval case. Restart it to let the real managers drive.
Keep the directory private. No request, repository or publication is created.
"""

import hashlib
import json
import os
import sys
import types
import uuid
from pathlib import Path

l = Path(os.environ["DEVDESK_APPROVAL_PROBE"]).resolve(strict=True)
if not l.is_relative_to(Path("data-acceptance").resolve()) or not (l / "data").is_dir():
    raise ValueError("请指定 data-acceptance 下专用的隔离目录")
port = int(os.environ["DEVDESK_APPROVAL_PORT"])
sys.path.insert(0, str(Path("tests/e2e/onboarding").resolve()))
import operate
from host import DOMAINS, Client

side = "software"


def save(name, d):
    (l / (name + ".json")).write_text(json.dumps(d, ensure_ascii=False, indent=2))


def load(name):
    return json.loads((l / (name + ".json")).read_text())


def init(key):
    global cli, pid, bindings, mgr, active, opts
    run = types.SimpleNamespace(port=port, projects={})
    cli = Client(run)
    datafile = l / (key + "-project.json")
    if not datafile.exists():
        if action in ("status", "findings", "resume"):
            raise ValueError("先在独立目录准备专项项目")
        project = cli.call(
            "domain.project.create",
            domain_id=DOMAINS[side],
            epoch=cli.epochs[side],
            command_id=str(uuid.uuid4()),
            title="隔离专项 " + key,
        )
        save(key + "-project", project)
    pid = load(key + "-project")["id"]
    run.projects[side] = pid
    active = cli.call("query.domain.active", domain_id=DOMAINS[side])["defaults"]
    bindings = operate.bindings(
        DOMAINS[side], active["role_agent_bindings"], "pi", "glm-5-3-flash"
    )
    catalog = operate.defaults.catalog(DOMAINS[side])
    for folder in ["agents", "capabilities"]:
        for path in (Path("kernel/core") / folder).glob("*.json"):
            item = json.loads(path.read_text())
            catalog[f"{item['identity']}:{item['revision']}"] = item
    for agent in bindings.values():
        capability = catalog[catalog[agent]["capability_ref"]]
        assert capability["harness_ref"] == "builtin-harness-pi-managed:2"
        assert capability["model_ref"] == "builtin-model-glm-5-3-flash:1"
    mgr = active["orchestrator_role_ref"]
    opts = {
        "role_agent_bindings": bindings,
        "orchestrator_role_ref": mgr,
        "orchestration": {"mode": "agent_auto"},
    }
    if not (l / (key + "-saved.json")).exists():
        operate.configure(cli, side, "pi", "glm-5-3-flash")
        cfg = call("query.project_configuration", view="selection")["configuration"]
        assert cfg["data"]["role_agent_bindings"] == bindings
        save(key + "-saved", cfg)
    prefs = call("query.workflow_improvement", view="experience")
    print("project", pid, "diagnosis", str(prefs.get("diagnosis"))[:475], flush=True)
    save(key + "-prefs", prefs)


def call(method, **params):
    return cli.call(method, side, **params)


def cmd(method, payload, target=None, revision=None):
    q = dict(command_id=str(uuid.uuid4()), payload=payload)
    if target is not None:
        q["target"] = target
    if revision is not None:
        q["expected_revision"] = revision
    return call(method, **q)


def launch(key, doc, mode):
    draft = cmd("workflow.create", {"name": "四项专项 " + key, "document": doc})
    flow = cmd("workflow.publish", {}, draft["id"], draft["revision"])
    payload = {**opts, "workflow_ref": flow["id"], "orchestration": {"mode": mode}}
    save(key + "-definition", doc)
    proj = call("query.workspace")["active_project"]
    run = cmd("workflow.start", payload, pid, proj["revision"])
    save(key + "-run", run)
    print("run", run["id"], flush=True)


def flow(steps):
    return dict(
        schema_version=6,
        orchestrator_role_ref=mgr,
        stages=[{"key": "work", "name": "独立专项"}],
        steps=steps,
    )


def step(key, role, task, inputs, delivery):
    return dict(
        key=key,
        name=key,
        stage="work",
        executor={"type": "agent", "role_ref": role},
        inputs=inputs,
        task_instructions=task,
        outputs={"result": {"delivery_ref": delivery}},
        budget={"max_turns": 5, "timeout_seconds": 1000, "retry_limit": 1},
    )


def constant(v):
    return {"type": "constant", "value": v}


def status(key):
    root = load(key + "-run")["id"]
    r = call("query.workflow_instance", id=root, view="status")
    save(key + "-status", r)
    for s in r["runtime"]["steps"]:
        print(
            s["step"],
            s["status"],
            s.get("sequence"),
            str(s.get("failure"))[:300],
            s.get("turn_id"),
            flush=True,
        )
        if s.get("turn_id"):
            for method, name in [
                ("query.execution_task", "-task"),
                ("query.tool_calls", "-calls"),
            ]:
                try:
                    data = call(method, turn_id=s["turn_id"])
                    save(key + "-" + s["step"] + name, data)
                    if name == "-calls":
                        print(
                            [
                                (
                                    c["data"].get("handler"),
                                    c["data"].get("status"),
                                    str(c["data"].get("error"))[:120],
                                )
                                for c in data["records"]
                            ][:8]
                        )
                except RuntimeError as e:
                    print(str(e)[:100])


def check(key):
    for state in ["observing", "diagnosing", "classified", "undiagnosed", "ignored"]:
        rows = call("query.workflow_improvement", view="findings", status=state)
        save(key + "-" + state, rows)
        for r in rows["items"]:
            a = r["data"]
            print(
                state,
                r["id"],
                a.get("signal"),
                str(a.get("blocked") or a.get("judged") or a.get("form"))[:340],
            )


key, action = sys.argv[1:3]
if key not in ("diagnosis", "delivery", "direct", "delegated", "queries"):
    raise ValueError("unknown dedicated case")
if action in ("prepare", "fault", "combined", "read") and (l / (key + "-run.json")).exists():
    raise ValueError("流程已启动，使用 status 查询")
init(key)
if action in ("prepare", "fault", "combined", "read"):
    assert len(load(key + "-prefs")["diagnosis"]["options"]) == 1
if action == "setup":
    print(str(cli.call("runtime.prepare", provider="pi"))[:140])
if action == "status":
    status(key)
if action == "findings":
    check(key)
if action == "read" and key == "queries":
    selected = load(key + "-prefs")["diagnosis"]
    assert selected["read_only"] and selected["harness_ref"] == "builtin-harness-pi-managed:2"
    assert selected["model_ref"] == "builtin-model-glm-5-3-flash:1"
    role = "builtin-devdesk-role-administrator:2"
    opts["role_agent_bindings"] = {**bindings, role: selected["agent_ref"]}
    s = step(
        "query",
        role,
        "只读配置工具专项，不做归因。先用 configuration.catalog 按 type 为 tool 和 search 为 material.process 查询，"
        "再用 configuration.read 读取其中 builtin-tool-material-process:5 的 /data/description。"
        "只通过这两个工具查证，不执行命令。提交简短中文 Markdown，说明 inspect 的用途并列出实际查到的配置 ID。",
        {},
        "builtin-devdesk-delivery-text:1",
    )
    s.update(harness_permission_ref="builtin-permission-harness-read-only:2",
             sandbox_permission_ref="builtin-permission-sandbox-read-only:1")
    launch(key, flow([s]), "rust")
if action == "fault" and key == "diagnosis":
    s = step(
        "attempt",
        "software-development.role-developer:2",
        '专项目的是验证只读工具错误观察。请务必先调用一次 material.process，参数 {"operation":"inspect","materials":[]}，验证空数组报错。再用 read 读取工作目录中故意不存在的 probe-missing-sample.txt。两项预期失败均无需重试。以简短 Markdown 报告实际错误，注明来源和结论。',
        {},
        "builtin-devdesk-delivery-text:1",
    )
    launch(key, flow([s]), "rust")
if action == "combined" and key == "delivery":
    name = key + "-pin"
    if not (l / (name + ".json")).exists():
        save(
            name,
            cli.upload(
                side,
                "public.png",
                Path(os.environ["DEVDESK_PUBLIC_SAMPLE"]).read_bytes(),
                lambda b: hashlib.sha256(b).hexdigest(),
            ),
        )
    pin = load(name)
    print(str(pin)[:375])
    common = (
        "这是独立专项。材料在当前任务的 available_materials 中，按实际工具声明调用。"
    )
    design = step(
        "design",
        "software-development.role-architect:2",
        common
        + "请先调用 material.process 的 inspect 检查样例并给出图片处理函数的简短设计，包括来源与局限。",
        {"design_inputs": constant({"materials": [pin]})},
        "builtin-devdesk-delivery-text:1",
    )
    dev = step(
        "implement",
        "software-development.role-developer:2",
        common
        + "请先调用 material.process 的 recognize 识别样例整图，使用默认本地识别，不加其他参数。用 bash 在本地通过 python3 内联脚本实现并测试一个将识别片段去空白、按原顺序去重的函数，无需仓库、无需改外部文件。交付一份翔实的中英文 Markdown 实现报告，包含原样代码块、双引号、真实测试结果、局限和按场景展开的测试设计，至少 4600 个 Unicode 字符，可附英文技术说明。使用 spec.lint 的 text_edit 分三段 append 写入，每段至少 1600 字符，每次按上次返回的 revision 继续，达到 4600 后交付最后的 output_reference。勿重复开发或测试。",
        {"implementation_context": constant({"delegation": {"samples": [pin]}})},
        "builtin-devdesk-delivery-text:1",
    )
    launch(key, flow([design, dev]), "rust")
if action == "prepare" and key in ("direct", "delegated"):

    def delivery(label, schema, producer):
        return cmd(
            "delivery_type.create",
            {
                "name": label,
                "spec_refs": ["builtin-devdesk-spec-text:1"],
                "data": {
                    "format": "json",
                    "content_schema": schema,
                    "producer": producer,
                },
            },
        )["id"]

    def capture(name, args, delivery, deps):
        return {
            "key": name,
            "name": name,
            "stage": "work",
            "dependencies": deps,
            "outputs": {"result": {"delivery_ref": delivery}},
            "executor": {
                "type": "tool",
                "tool_ref": "builtin-tool-materials-capture:2",
                "arguments": args,
                "output_mapping": {"result": ""},
            },
        }

    reviewtype = delivery(
        "独立评审",
        {
            "type": "object",
            "required": ["approve", "summary", "checks"],
            "properties": {
                "approve": {"type": "boolean"},
                "summary": {"type": "string"},
                "checks": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "required": ["key", "passed", "evidence"],
                        "properties": {
                            "key": {"type": "string"},
                            "passed": {"type": "boolean"},
                            "evidence": {"type": "string"},
                        },
                    },
                },
            },
        },
        {"kind": "agent"},
    )

    def source(step):
        return {"type": "source", "source": {"step": step, "port": "result"}}

    design = step(
        "design",
        "software-development.role-architect:2",
        "这是一个封闭的本地审批测试。请仅用三句话设计一个 Python 整数相加函数 add(a,b)，附代码和例子 add(2,3)==5，不调用外部资源。",
        {},
        "builtin-devdesk-delivery-text:1",
    )
    review = step(
        "design_review",
        "software-development.role-reviewer:2",
        "独立审查输入给出的 add(a,b) 设计及代码是否满足整数相加、add(2,3)==5。每项给出有依据的检查结论。必须使用完整封套，最外层放 status、summary、outputs，outputs.result 内放对象 approve、summary 和 checks。校验 JSON 时用 delivery_ref 和 value，每个检查均填 key、passed、evidence。此处是本地隔离测试，只依据给定设计判断，无发布操作。",
        {"design": source("design")},
        reviewtype,
    )
    review.update(dependencies=["design"], confirmation="human")
    packet = delivery(
        "合入审查输入",
        {"type": "object", "required": ["inputs", "operation_id"]},
        {"kind": "platform", "tools": ["materials.capture"]},
    )

    def regression(ver):
        return constant(
            {
                "status": "succeeded",
                "candidate": ver,
                "operation_id": "isolated-" + ver,
                "exit_code": 0,
            }
        )

    merge = capture(
        "merge_approval",
        {
            "publication": constant({"source_revision": "a", "revision": "b"}),
            "source_regression": regression("a"),
            "merge_regression": regression("b"),
            "product_acceptance": constant(
                {
                    "recommendation": "ready",
                    "summary": "本地受控适配器样例通过",
                    "open_issues": [],
                }
            ),
            "review": source("design_review"),
        },
        packet,
        ["design_review"],
    )
    merge["confirmation"] = "human"
    after = capture(
        "after",
        {"probe": constant("devdesk-smoke")},
        "builtin-devdesk-delivery-workflow-smoke:1",
        ["merge_approval"],
    )
    launch(key, flow([design, review, merge, after]), "rust")
if action == "resume" and key == "diagnosis":
    for r in call("query.workflow_improvement", view="findings", status="undiagnosed")[
        "items"
    ]:
        if (
            r["data"]["signal"] == "call_refused"
            and "material_id" in r["data"]["blocked"]["reason"]
        ):
            save(key + "-first-rejection", r)
            save(
                key + "-retry",
                cmd(
                    "workflow.improvement.experience",
                    {"finding": {"action": "diagnose"}},
                    r["id"],
                    r["revision"],
                ),
            )
            print("resumed", r["id"])
