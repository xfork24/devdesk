#!/usr/bin/env python3
"""One small real Feature of the software package under one way of scheduling, on a set-up run's Host.

    start  RUN MODE BRANCH --requirement FILE   a project of its own on BRANCH, then the Feature
    drive  RUN MODE                             record progress until it ends; under `manual` also dispatch and accept
    waits  RUN MODE                             what a person has to decide, with the proposal
    decide RUN MODE STEP --reason TEXT [--rework]
    operate RUN MODE                            confirm each review that approves with every check and criterion passed

`operate` prints any other confirmation and leaves it to a person; `drive` never confirms anything for a person. State is kept in data-acceptance/RUN/drivers/MODE.json."""
import argparse
import json
import sys
import time
import uuid
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path[:0] = [str(ROOT / "tests/e2e/onboarding"), str(ROOT / "tests/live")]
import scenario  # noqa: E402
from delivery_target import is_isolated_target  # noqa: E402
from host import DOMAINS, Client  # noqa: E402
from operate import CONFIGURATION  # noqa: E402
from workflow_observer import read_workflow_tree  # noqa: E402

REPOSITORY = "xfork24/devdesk-project-2"
MODES = ("manual", "rust", "agent-workflow", "agent-auto")
OPEN = ("waiting_confirmation", "waiting_input", "awaiting_acceptance")


class Trial:
    def __init__(self, run, mode):
        self.run, self.mode = scenario.load(run), mode
        self.host = Client(self.run)
        self.path = self.run.home / "drivers" / f"{mode}.json"
        self.path.parent.mkdir(exist_ok=True)
        self.state = json.loads(self.path.read_text()) if self.path.exists() else {}

    def rpc(self, method, params=None):
        extra = {"project_id": self.state["project"]} if "project" in self.state else {}
        return self.host.call(method, **{**extra, "domain_epoch": self.host.epochs["software"], **(params or {})})

    def command(self, method, target, revision, payload):
        return self.rpc(method, {"command_id": str(uuid.uuid4()), "target": target, "expected_revision": revision, "payload": payload})

    def save(self, **more):
        self.state.update(more)
        self.path.write_text(json.dumps(self.state, ensure_ascii=False, indent=2) + "\n")

    def tree(self):
        return read_workflow_tree(self, self.state["root"])

    def allow(self, branch):
        """Only the isolated branch and what the platform derives from it may be published."""
        if not is_isolated_target(REPOSITORY, branch, "0" * 40):
            raise SystemExit(f"{branch} 不是约定的隔离分支")
        path = self.run.data / "core/github-publication-policy.json"
        policy = json.loads(path.read_text())
        known = {(item["repository"], item["branch"]) for item in policy["targets"]}
        for name in (branch, f"{branch}/devdesk/features/*", "devdesk/features/*"):
            if (REPOSITORY, name) not in known:
                policy["targets"].append({"repository": REPOSITORY, "branch": name, "actor_id": self.run.actor_id,
                                          "policy": {"mode": "local_unprotected"}})
        path.write_text(json.dumps(policy, indent=2))

    def start(self, branch, requirement, title):
        if self.state.get("root"):
            raise SystemExit(f"{self.mode} 已经启动")
        self.allow(branch)
        active = self.host.call("query.domain.active", domain_id=DOMAINS["software"])
        if "project" not in self.state:
            made = self.host.call("domain.project.create", domain_id=DOMAINS["software"], epoch=active["epoch"], command_id=str(uuid.uuid4()),
                                  title=f"调度方式 {self.mode}", connection={"repository": REPOSITORY, "mainline": branch})
            self.save(project=made["id"], branch=branch)
        for _ in range(100):
            if self.rpc("query.workspace")["repository_ready"]:
                break
            time.sleep(3)
        project = self.rpc("query.workspace")["active_project"]
        payload = {key: active["defaults"][key] for key in CONFIGURATION if key in active["defaults"]}
        payload["orchestration"] = {"mode": self.mode}
        payload["test_configuration"] = self.rpc("query.project_test_configuration")["configuration"]
        saved = self.command("project.configuration.update", project["id"], project["revision"], payload)
        feature = self.rpc("domain.entity.put", {
            "epoch": active["epoch"], "entity_id": str(uuid.uuid4()), "type_ref": "software-development.feature:1", "command_id": str(uuid.uuid4()),
            "expected_revision": 0, "relations": {}, "data": {"title": title, "initial_requirement": requirement, "target_branch": branch}})
        started = self.rpc("domain.workflow.start", {
            "epoch": active["epoch"], "entity_id": feature["id"], "expected_revision": feature["revision"], "command_id": str(uuid.uuid4()),
            "work_configuration_ref": saved["id"], "inputs": {}})
        self.save(feature=feature["id"], root=started["execution_id"], started=time.time(), tests=payload["test_configuration"])
        print(f"{self.mode} 已启动 {self.state['root']}")

    def push(self, tree):
        """The scheduling actions a person takes in the workbench under `manual`."""
        for identity, instance in reversed(list(tree.items())):
            if instance["runtime"]["status"] in ("completed", "cancelled"):
                continue
            view = self.rpc("query.workflow_control", {"id": identity, "view": "summary", "limit": 64})
            for method, payload in self.moves(view):
                try:
                    self.command(method, identity, view["record"]["revision"], payload)
                    self.note(method, payload.get("step", ""))
                except RuntimeError as error:
                    if not any(code in str(error) for code in ("revision_conflict", "resource_conflict")):
                        raise
                break

    @staticmethod
    def moves(view):
        if "complete" in view["allowed_actions"]:
            yield "workflow.complete", {}
        for row in view["steps"]:
            step = row["execution"]
            if row["actions"]["dispatch"]["allowed"]:
                yield "workflow.step.dispatch", {"step": step["step"], "execution_id": step["id"]}
            elif step["status"] in ("awaiting_acceptance", "waiting_confirmation") and row["actions"]["accept"]["allowed"]:
                yield "workflow.step.accept", {"step": step["step"], "execution_id": step["id"], "input_digest": step["input_digest"], "outputs": step["outputs"]}

    def note(self, *words):
        line = " ".join([time.strftime("%H:%M:%S"), self.mode, *words])
        with self.path.with_suffix(".log").open("a") as log:
            log.write(line + "\n")
        print(line, flush=True)

    def drive(self):
        seen = {}
        while True:
            try:
                tree = self.tree()
                for instance in tree.values():
                    for step in instance["runtime"]["steps"]:
                        if step["status"] != seen.get(step["id"], "queued"):
                            seen[step["id"]] = step["status"]
                            self.note(step["step"], f"R{step.get('round', 1)}", step["status"], json.dumps(step.get("failure") or "", ensure_ascii=False)[:160])
                status = tree[self.state["root"]]["runtime"]["status"]
                if status in ("completed", "cancelled", "failed"):
                    self.save(finished=time.time(), status=status)
                    self.note("流程", status)
                    return int(status != "completed")
                if self.mode == "manual":
                    self.push(tree)
            except (OSError, RuntimeError) as error:
                self.note("读取失败", str(error)[:200])
            time.sleep(4)

    def waiting(self):
        for identity, instance in self.tree().items():
            for step in instance["runtime"]["steps"]:
                if step["status"] in OPEN:
                    yield identity, instance, step

    def waits(self):
        for identity, instance, step in self.waiting():
            print(step["step"], step["status"], step["id"], identity)
            print(json.dumps(instance["completion_status"].get(step["id"]), ensure_ascii=False)[:1500])
            whole = self.rpc("query.workflow_instance", {"id": identity})
            for port, output in (step.get("outputs") or {}).items():
                print(port, json.dumps(whole["outputs"][output]["value"], ensure_ascii=False, indent=1)[:6000])
        for request in self.rpc("query.orchestration", {"root_instance_id": self.state["root"]}).get("decisions", []):
            if request["data"]["status"] == "pending":
                print("主管请示", json.dumps(request, ensure_ascii=False)[:3000])

    def operate(self):
        left = set()
        while self.state.get("status") is None:
            try:
                for identity, _, step in self.waiting():
                    if step["status"] != "waiting_confirmation" or step["id"] in left:
                        continue
                    whole = self.rpc("query.workflow_instance", {"id": identity})
                    values = [whole["outputs"][output]["value"] for output in step["outputs"].values()]
                    if all(approved(value, step["step"]) for value in values):
                        self.decide(step["step"], f"评审同意，{sum(len(v.get('criteria', [])) for v in values)} 条判据逐条有依据，没有未通过项", False)
                    else:
                        self.note(step["step"], "需要人工判断", json.dumps(values, ensure_ascii=False)[:1500])
                    left.add(step["id"])
            except (OSError, RuntimeError) as error:
                self.note("读取失败", str(error)[:200])
            time.sleep(4)
            self.state = json.loads(self.path.read_text())

    def decide(self, name, reason, rework):
        for identity, _, step in self.waiting():
            if step["step"] != name or step["status"] != "waiting_confirmation":
                continue
            view = self.rpc("query.workflow_control", {"id": identity, "view": "summary", "limit": 64})
            method = "workflow.step.rework" if rework else "workflow.step.confirm"
            self.command(method, identity, view["record"]["revision"], {
                "step": step["step"], "execution_id": step["id"], "input_digest": step["input_digest"], "outputs": step["outputs"], "reason": reason})
            return self.note(method, name)
        raise SystemExit(f"{name} 现在没有等待确认")


def approved(value, step):
    """Before there is code, a review may leave a criterion to the reviews of the code."""
    fine = ("passed", "not_applicable") + (("not_reviewed",) if step in ("requirements_review", "design_review", "plan_review") else ())
    rows = value.get("criteria", []) if isinstance(value, dict) else []
    return bool(rows) and value.get("approve") is True and all(check["passed"] for check in value["checks"]) \
        and all(row["verdict"] in fine for row in rows)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("action", choices=("start", "drive", "waits", "decide", "operate"))
    parser.add_argument("run")
    parser.add_argument("mode", choices=MODES)
    parser.add_argument("name", nargs="?", help="start 时是分支，decide 时是步骤")
    parser.add_argument("--requirement", type=Path)
    parser.add_argument("--reason")
    parser.add_argument("--rework", action="store_true")
    args = parser.parse_args()
    trial = Trial(args.run, args.mode)
    if args.action == "start":
        text = args.requirement.read_text()
        return trial.start(args.name, text, text.splitlines()[0].lstrip("# "))
    if args.action == "decide":
        return trial.decide(args.name, args.reason, args.rework)
    if args.action == "operate":
        return trial.operate()
    return trial.drive() if args.action == "drive" else trial.waits()


if __name__ == "__main__":
    sys.exit(main())
