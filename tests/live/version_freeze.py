#!/usr/bin/env python3
"""A workflow that is running keeps the revisions it started with; a later one uses the new ones.

    version_freeze.py --url URL [--out FILE]

In a project of its own: publish a workflow and start it under `manual`; then publish a second revision of
the workflow and of the Spec its output follows, and only then dispatch the instance. After it, start another
one. Each takes one real turn, and the word it answers with is the word of its own revision."""
import argparse
import json
import sys
from pathlib import Path
from uuid import uuid4

from client import Client
from probe_default_combinations import FAILED, READ_ONLY, combinations

SCHEMA = {"type": "object", "required": ["word"], "additionalProperties": False, "properties": {"word": {"type": "string"}}}


def spec(word):
    return {"schema_version": 3, "body": f"The value of word is exactly {word}.",
            "checks": [{"key": "word", "name": "Word", "instructions": f"word is {word}."}]}


def document(role, delivery):
    return {"schema_version": 6, "stages": [{"key": "only", "name": "Only"}], "steps": [{
        "key": "answer", "name": "Answer", "stage": "only", "executor": {"type": "agent", "role_ref": role},
        "task_instructions": "Return the word that the Spec of your output prescribes. Use no tools.",
        "outputs": {"result": {"delivery_ref": delivery}},
        "budget": {"max_turns": 1, "timeout_seconds": 600, "retry_limit": 0}, **READ_ONLY}]}


class Check:
    def __init__(self, url):
        self.client = Client(url, timeout=120)
        self.rows = []

    def expect(self, name, passed, seen=None):
        self.rows.append({"check": name, "passed": bool(passed), "seen": seen})
        print("PASS" if passed else "FAIL", name, "" if passed else json.dumps(seen, ensure_ascii=False)[:400], flush=True)

    def read(self, instance):
        return self.client.rpc("query.workflow_instance", {"id": instance})

    def publish(self, draft):
        return self.client.command("workflow.publish", draft["id"], draft["revision"])["id"]

    def start(self, workflow, chosen):
        project = self.client.rpc("query.workspace")["active_project"]
        return self.client.command("workflow.start", self.client.project, project["revision"], {
            "workflow_ref": workflow, "role_agent_bindings": {chosen["role"]: chosen["agent"]},
            "orchestration": {"mode": "manual"}, **READ_ONLY})["id"]

    def dispatch(self, instance):
        view = self.client.rpc("query.workflow_control", {"id": instance, "view": "summary", "limit": 8})
        step = view["steps"][0]["execution"]
        self.client.command("workflow.step.dispatch", instance, view["record"]["revision"], {"step": step["step"], "execution_id": step["id"]})

    def answer(self, instance):
        def done(view):
            return view["runtime"]["steps"][0]["status"] in FAILED | {"awaiting_acceptance", "completed"}
        view = self.client.wait(lambda: self.read(instance), done, 600)
        output = (view["runtime"]["steps"][0].get("outputs") or {}).get("result")
        return view["outputs"][output]["value"]["word"] if output else view["runtime"]["steps"][0]

    def run(self):
        call, chosen = self.client.command, combinations(package="software-development")[0]
        active = self.client.rpc("query.domain.active", {"domain_id": "software-development"})
        self.client.domain_epoch = active["epoch"]
        self.client.project = self.client.rpc("domain.project.create", {
            "domain_id": "software-development", "epoch": active["epoch"], "command_id": str(uuid4()), "title": "Version freeze"})["id"]
        old = {"spec": call("spec.create", payload={"name": "Frozen word", "data": spec("ALPHA")})}
        kind = {"name": "Frozen word", "data": {"body": "One word", "format": "json", "content_schema": SCHEMA}}
        old["delivery"] = call("delivery_type.create", payload={**kind, "spec_refs": [old["spec"]["id"]]})
        old["workflow"] = self.publish(call("workflow.create", payload={"name": "Frozen", "document": document(chosen["role"], old["delivery"]["id"])}))
        first = self.start(old["workflow"], chosen)

        new = {"spec": call("spec.revise", old["spec"]["id"], old["spec"]["revision"], {"name": "Frozen word", "data": spec("OMEGA")})}
        new["delivery"] = call("delivery_type.revise", old["delivery"]["id"], old["delivery"]["revision"], {**kind, "spec_refs": [new["spec"]["id"]]})
        draft = call("workflow.draft.create", payload={"workflow_ref": old["workflow"], "document": document(chosen["role"], new["delivery"]["id"])})
        new["workflow"] = self.publish(draft)
        identity = {name: [str(side[name]["id"] if isinstance(side[name], dict) else side[name]) for side in (old, new)] for name in old}
        self.expect("新修订沿用原标识，版本号加一", all(
            a.rsplit(":", 1)[0] == b.rsplit(":", 1)[0] and int(b.rsplit(":", 1)[1]) == int(a.rsplit(":", 1)[1]) + 1
            for a, b in identity.values()), identity)
        words, pinned = [], []
        for instance in (first, None):
            instance = instance or self.start(new["workflow"], chosen)
            pinned.append(self.read(instance)["record"]["data"]["workflow_ref"])
            self.dispatch(instance)
            words.append(self.answer(instance))
            # A project has one open root workflow at a time.
            call("workflow.cancel", instance, self.read(instance)["record"]["revision"], {"reason": "已核对本实例使用的修订"})
            self.client.wait(lambda: self.read(instance), lambda view: view["runtime"]["status"] == "cancelled", 120)
        self.expect("两个实例各自锁定启动时的流程修订", pinned == [old["workflow"], new["workflow"]], pinned)
        self.expect("先启动的实例按旧规范产出，后启动的按新规范产出", words == ["ALPHA", "OMEGA"], words)
        kept = self.client.rpc("query.workflow", {"id": old["workflow"]})
        text = json.dumps(kept, ensure_ascii=False)
        self.expect("旧修订仍可读，正文引用旧交付类型", old["delivery"]["id"] in text and new["delivery"]["id"] not in text, text[:400])
        return {"project": self.client.project, "revisions": identity, "checks": self.rows}


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--url", required=True)
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    check = Check(args.url)
    report = check.run()
    if args.out:
        args.out.write_text(json.dumps(report, ensure_ascii=False, indent=2) + "\n")
    sys.exit(not all(row["passed"] for row in check.rows))


if __name__ == "__main__":
    main()
