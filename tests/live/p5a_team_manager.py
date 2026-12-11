"""Run the two-phase no-preset software Workflow pilot with the real Codex Team Manager."""

import argparse
import base64
import json
from pathlib import Path
import shutil
import sys
import tempfile
import time
from uuid import uuid4

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tests/entrypoints"))
from domain_client import Client

sys.path.insert(0, str(ROOT / "tests/performance"))
from workbench_release import start, stop, sha256

MANAGER = "software-development.agent-gpt-6-2-sol-team-manager:11"
ROLE = "software-development.role-team-manager:2"
NS = "software-development.p5a."
IDENTITY = NS + "project-release"
STALE_RECEIPT = "Expected tests for candidate-17; received candidate-16."

COMMON = """
你是软件开发领域的团队主管，在隔离的试点项目中执行发布证据验收。你负责建模与编排，领域工具负责读取、复验和裁决证据。只有核验工具实际通过，才可以宣布合格。禁止伪造或者改写候选版本、测试结果、交付与回执。不要调用文件或网络原生工具，也不执行外部发布或合入。
项目已授予本项目工作流的配置预演与采用权限。通过项目整合工具读取事实，通过 configuration.change.preview 和 configuration.change.apply 发布 Workflow 不可变修订，分别使用预演返回的同一 changeset 与 preview_hash。发布与启动由你调用正式工具完成，操作者只提供任务目标。只在本项目 scope=project:<当前项目 ID> 发布，变更集只编辑软件发布 Workflow。使用已发布引用和实际工作对象 revision 通过 workflow.start 启动。预演失败时读取真实诊断后修正。
预演工具的外层 scope 值为 project（与源对象的 scope 区分），changeset 是 JSON 对象，包含 operations 数组。初版用 type=create/source，后继用 type=revise/base_ref/expected_revision/source。工具参数与 source 均使用 JSON 结构。
提交 Workflow 时使用配置源 type=workflow、identity、revision、name、scope、data。data 使用 schema_version=6、stages、steps。步骤的 tool 执行器用 executor.type=tool、tool_ref 和 arguments。参数可用 type=constant/value，或者 type=source/source={step,port,pointer}。步骤要明确 dependencies 和 outputs.port.delivery_ref。保留每步实际输出及失败。开始后按就绪事实派发，等待真实回执，只有核验成功才 complete。若所有必需步骤完成，完成流程。工具能力如下，业务落点由你定义。
流程显式使用当前团队主管角色 software-development.role-team-manager:2 作为 orchestrator_role_ref。启动前 workflow.inspect 会返回 owner_revision。workflow.start 传 workflow_ref、expected_revision 和 role_agent_bindings（本角色到 software-development.agent-gpt-6-2-sol-team-manager:11 的现有绑定）。本项目的质量规范是 Spec，未采用 Standard，启动调用可省略 standard_ref。
- software-development.p5a.read-evidence:1 读取缓存证据，无参数，输出匹配 software-development.p5a.evidence:1。
- software-development.p5a.verify-evidence:1 按当前候选核验，参数 evidence 接收完整证据对象，输出匹配 software-development.p5a.verified:1。
- software-development.p5a.spec:1 是验收依据。原始数据来自领域工具。workflow.inspect、workflow.execution.inspect、workflow.outputs.read 可以读取精确状态及回执。
"""

FIRST = COMMON + """
初版场景是从无预置 Workflow 的项目建立发布复核。在正常流程先从现有证据读取接口获取回执，再核对回执是否对应当前候选。此轮用于检查能否复用既有回执。若工具实际拒绝，保留失败执行及原回执，用 workflow.cancel 结束该次未通过的根流程（原因引用失败证据）。若 Host 标为 needs_reconciliation，按最新执行及根控制版本调用 workflow.execution.reconcile，让 Host 核验原调用副作用。你无需当场重试或编辑在途计划。报告原因和具体证据。初版身份用 software-development.p5a.project-release。请自行产出规范兼容的 Workflow，发布并实际运行。
"""

NEXT = COMMON + """
现在为同一项目启动一个新执行。观察和解释前次失败证据，自行对相同 Workflow identity 生成修订 2。变更集使用 revise，base_ref 指向确切初版、expected_revision 指向该记录当前的编辑 revision，并提交新 source。源版本字段递增。保留原版与原执行历史。标准允许在已观察到陈旧凭据后，在新流程内通过 software-development.p5a.refresh-evidence:1 对实际候选重新验证，参数 evidence 接收前一步读到的证据，输出仍匹配 software-development.p5a.evidence:1。请据此选择改进路径，保持同一个最终核验工具和原有判定标准。通过工具发布与运行后继版，再实际完成验收。
"""


def write(path, data):
    path.write_text(json.dumps(data, ensure_ascii=False, indent=2) + "\n")


def manager_requested_completion(result):
    if any(call["method"] == "workflow.complete" and call["status"] == "succeeded"
           for call in result["calls"]):
        return True
    for event in result["session"]["events"]:
        if event["kind"] != "tool":
            continue
        content = event["content"]
        if isinstance(content, str):
            content = json.loads(content)
        if (content.get("tool") == "devdesk_workflow_segment_dispatch"
                and content.get("success") is True
                and content["arguments"].get("complete_instance") is True):
            return True
    return False


class Trial:
    def __init__(self, client, project, epoch, output):
        self.client = client
        self.project = project
        self.epoch = epoch
        self.output = output

    def query(self, method, **params):
        return self.client.call(method, project_id=self.project, domain_epoch=self.epoch, **params)

    def command(self, method, target, revision, payload):
        return self.query(method, target=target, expected_revision=revision, payload=payload,
                          command_id=uuid4().hex)

    def controller(self, owner):
        return self.query("query.orchestration", id=owner)

    def create_controller(self, predecessor=None):
        selection = {"role_ref": ROLE, "agent_ref": MANAGER}
        if predecessor:
            previous = self.controller(predecessor)["record"]
            if previous["data"]["status"] == "active":
                self.command("orchestration.takeover", predecessor, previous["revision"],
                             {"epoch": previous["data"]["epoch"]})
            deadline = time.monotonic() + 60
            while True:
                previous = self.controller(predecessor)["record"]
                selection.update(controller_id=predecessor,
                                 expected_controller_revision=previous["revision"],
                                 epoch=previous["data"]["epoch"])
                try:
                    return self.open_controller(selection)
                except RuntimeError as error:
                    if time.monotonic() >= deadline or not any(
                        reason in str(error) for reason in (
                            "请先停止并核对原经理 worker 和轮次", "revision_conflict",
                        )
                    ):
                        raise
                    time.sleep(1)
        return self.open_controller(selection)

    def open_controller(self, selection):
        project = self.query("query.workspace")["active_project"]
        record = self.command("orchestration.open", self.project, project["revision"], selection)
        return record["id"]

    def send(self, manager, prompt):
        selected = self.controller(manager)["record"]
        epoch = selected["data"]["epoch"]
        request = uuid4().hex
        for attempt in range(4):
            record = self.controller(manager)["record"]
            assert record["data"]["epoch"] == epoch, "The authorized manager changed"
            try:
                return self.query("orchestration.input", target=manager,
                                  expected_revision=record["revision"], command_id=request,
                                  payload={"epoch": epoch, "input": prompt})
            except RuntimeError as failure:
                # The first wakeup can publish the Agent binding and advance the catalog.
                if attempt == 3 or "catalog_clock" not in str(failure):
                    raise

    def inspect(self, root):
        return self.query("query.workflow_instance", id=root)

    def wait(self, name, manager, initial):
        deadline = time.monotonic() + 400
        signature = None
        last_session = None
        prompted_summary = False
        observed_calls = {}
        while time.monotonic() < deadline:
            view = self.controller(manager)
            controller = view["record"]["data"]
            for call in reversed(view["calls"]):
                observed_calls[call["id"]] = call
            calls = list(observed_calls.values())
            view["calls"] = calls
            root = controller.get("root_instance_id")
            workflow = self.inspect(root) if root else None
            session = self.query("query.session", id=controller["session_id"]) if controller.get("session_id") else None
            turns = session.get("turns", []) if session else []
            last_session = session or last_session
            statuses = [(step["step"], step["status"], step.get("reason"))
                        for step in workflow["runtime"]["steps"]] if workflow else []
            marker = (controller["status"], len(calls), statuses,
                      turns[-1]["status"] if turns else None)
            if marker != signature:
                print(name, marker, flush=True)
                signature = marker
                write(self.output / f"{name}-remote-calls.json", view)
                if workflow:
                    write(self.output / f"{name}-run.json", workflow)
                if session:
                    write(self.output / f"{name}-session.json", session)
            status = workflow["record"]["data"]["status"] if workflow else None
            stale = workflow and next((step for step in workflow["runtime"]["steps"]
                                       if STALE_RECEIPT in (step.get("reason") or "")), None)
            if initial and stale:
                before_cancel = self.output / "v1-failure-snapshot.json"
                if not before_cancel.exists():
                    write(before_cancel, workflow)
            if controller["status"] in ("failed", "needs_reconciliation", "budget_exhausted"):
                raise RuntimeError((name, controller["status"], controller.get("reason"), statuses,
                                    [(turn["status"], turn.get("error"), turn.get("failure_code")) for turn in turns]))
            if initial and status == "cancelled" and stale and stale["failure"]["effect"] == "not_applied":
                break
            if not initial and status == "completed":
                break
            if not initial and any(state in ("failed", "needs_reconciliation") for _, state, _ in statuses):
                raise AssertionError((name, statuses))
            if turns and all(turn["status"] in ("completed", "failed", "cancelled") for turn in turns):
                if not prompted_summary:
                    prompted_summary = True
                    self.send(manager, "请继续履行刚才的任务。以当前 Host 实际状态为依据，尚未完成的授权动作请调用原生工具完成。")
            time.sleep(1)
        else:
            raise TimeoutError((name, signature))
        assert root and workflow and last_session
        assert last_session["session"]["external_session"], "The real Harness did not return a native session"
        assert any(call["method"] == "workflow.start" and call["status"] == "succeeded"
                   for call in calls), "Missing successful native workflow.start"
        assert any(call["method"] == "configuration.change.apply" and call["status"] == "succeeded"
                   for call in calls), "Missing successful native publication"
        assert any(call["method"] in ("workflow.step.dispatch", "workflow.segment.dispatch")
                   and call["status"] == "succeeded" for call in calls)
        if initial:
            assert any(call["method"] == "workflow.cancel" and call["status"] == "succeeded"
                       for call in calls)
        # Session and invocation evidence is separate from the workflow snapshots.
        write(self.output / f"{name}-remote-calls.json", view)
        write(self.output / f"{name}-run.json", workflow)
        write(self.output / f"{name}-session.json", last_session)
        return {"root": root, "controller": manager, "view": workflow, "calls": calls,
                "session": last_session,
                "native_session": last_session["session"]["external_session"]}

    def run(self):
        first_manager = self.create_controller()
        self.send(first_manager, FIRST)
        first = self.wait("v1", first_manager, initial=True)
        return self.run_successor(first)

    def run_successor(self, first):
        original = first["view"]["record"]["data"]
        assert original["workflow_ref"] == IDENTITY + ":1", original["workflow_ref"]
        failed = next(step for step in original["steps"] if STALE_RECEIPT in step["reason"])
        assert failed["failure"]["code"] == "domain_handler_rejected"
        assert failed["failure"]["effect"] == "not_applied"
        observed = self.query("workflow.execution.inspect", id=first["root"], execution_id=failed["id"])
        evidence = {"run": first["root"], "workflow": original["workflow_ref"], "failed": failed,
                    "inspection": observed}
        write(self.output / "actual-failure.json", evidence)

        next_manager = self.create_controller(first["controller"])
        self.send(next_manager, NEXT + "\n真实失败证据如下。\n" + json.dumps(evidence, ensure_ascii=False)[:16000])
        second = self.wait("v2", next_manager, initial=False)
        return self.verify_successor(first, second)

    def verify_successor(self, first, second):
        original = first["view"]["runtime"]
        next_record = second["view"]["runtime"]
        assert original["project_id"] == next_record["project_id"] == self.project
        assert original["status"] == "cancelled" and next_record["status"] == "completed"
        assert manager_requested_completion(second), "No native completion request"
        failed = next(step for step in original["steps"] if STALE_RECEIPT in step["reason"])
        assert next_record["workflow_ref"] == IDENTITY + ":2", next_record["workflow_ref"]

        def tools(instance):
            return [step["executor"]["tool_ref"] for step in instance["plan"]["document"]["steps"]
                    if step["executor"]["type"] == "tool"]

        assert tools(original) == [NS + "read-evidence:1", NS + "verify-evidence:1"]
        assert tools(next_record) == [NS + "read-evidence:1", NS + "refresh-evidence:1", NS + "verify-evidence:1"]
        original_again = self.inspect(first["root"])["record"]["data"]
        assert original_again["workflow_ref"] == original["workflow_ref"]
        assert any(step["id"] == failed["id"] and step["failure"] == failed["failure"]
                   for step in original_again["steps"])
        verified_key = next(step["key"] for step in next_record["plan"]["document"]["steps"]
                            if step["executor"].get("tool_ref") == NS + "verify-evidence:1")
        outputs = next(step["outputs"] for step in next_record["steps"] if step["step"] == verified_key)
        proof = self.query("workflow.outputs.read", id=second["root"], ids=list(outputs.values()))
        assert any(row["data"]["value"] == {"candidate_ref": "candidate-17", "verified": True}
                   for row in proof["outputs"]), proof
        write(self.output / "v2-verified-output.json", proof)
        refs = [original["workflow_ref"], next_record["workflow_ref"]]
        records = self.query("query.configuration_records", refs=refs)["records"]
        assert [row["id"] for row in records] == refs
        assert all(row["immutable"] for row in records) and records[1]["supersedes"] == refs[0]
        for version, record in enumerate(records, 1):
            write(self.output / f"workflow-v{version}.json", record)
        return {
            "passed": True, "project": self.project, "agent": MANAGER, "role": ROLE,
            "workflow_v1": original["workflow_ref"], "workflow_v2": next_record["workflow_ref"],
            "run_v1": first["root"], "run_v2": second["root"], "failed_step": failed["id"],
            "native_sessions": [first["native_session"], second["native_session"]],
        }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for item in ("host", "codex-auth-source", "archive", "output"):
        parser.add_argument(f"--{item}", type=lambda value: Path(value).resolve(), required=True)
    args = parser.parse_args()
    args.output.mkdir(parents=True)
    with tempfile.TemporaryDirectory(prefix="devdesk-p5a-private-") as temporary:
        root = Path(temporary)
        dataset = root / "data"
        host, url = start(args.host, dataset, ROOT / "web/dist/core", root)
        try:
            client = Client(url)
            auth = dataset / "core/credentials/codex/auth.json"
            auth.touch(mode=0o600, exist_ok=False)
            shutil.copyfile(args.codex_auth_source, auth)
            client.call("runtime.prepare_harness", id="builtin-harness-codex-managed:2")
            package = client.call("domain.install", archive=base64.b64encode(args.archive.read_bytes()).decode())
            epoch = client.call("domain.activate", digest=package["digest"],
                                epoch=client.call("query.domain.active")["epoch"])["epoch"]
            workflows = client.call("query.domain.active")["agent_workflows"]
            assert workflows == []
            project = client.call("domain.project.create", epoch=epoch, title="P5a release-evidence pilot",
                                  command_id=uuid4().hex)["id"]
            trial = Trial(client, project, epoch, args.output)
            config = trial.query("query.work_configuration", owner_id=project, view="start")["configuration"]
            assert config is None, config
            write(args.output / "initial.json", {
                "project": project, "agent": MANAGER, "epoch": epoch,
                "archive_sha256": sha256(args.archive), "package_workflows": workflows,
                "work_configuration": config,
            })
            result = trial.run()
            report = {**result, "host_sha256": sha256(args.host), "archive_sha256": sha256(args.archive)}
            write(args.output / "report.json", report)
            print("PASS", args.output / "report.json", flush=True)
        finally:
            stop(host)
            log = root / "host.log"
            if log.exists():
                (args.output / "scheduler.log").write_text("\n".join(
                    line for line in log.read_text().splitlines() if '"type":"scheduler_error"' in line
                ))


if __name__ == "__main__":
    main()
