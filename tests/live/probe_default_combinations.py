#!/usr/bin/env python3
"""One real read-only turn for each factory default combination of Harness and model.

Without --run-real-sessions this prints the combinations it would cover and exits: no
Host is contacted, no container starts and no model is called.

With the flag it needs a running Host whose selected package is active, whose
runtimes are prepared and whose provider logins work. It creates its own project there.
Each combination is checked for four things:
  tools       the tools the model reports having match the frozen read-only permission
  read_only   one attempt to create a file ends without a file
  envelope    the declared output arrives in the first turn, without a correction
  limits      a provider refusal carries a typed kind; if none happened, the recorded
              refusals of that Harness are replayed against the current adapter
"""
import argparse
import json
from pathlib import Path
import subprocess
import sys
from uuid import uuid4

ROOT = Path(__file__).resolve().parents[2]
PACKAGES = ("software-development", "domain-onboarding")
READ_ONLY = {
    "harness_permission_ref": "builtin-permission-harness-read-only:2",
    "sandbox_permission_ref": "builtin-permission-sandbox-read-only:1",
}
# Native tools a read-only session must not offer. MCode cannot drop a tool from the
# model's list; its sessions are told not to call it (tool_visibility.rs).
HIDDEN = {
    "pi": {"bash", "edit", "write"},
    "opencode": {"shell", "bash", "edit", "write", "patch"},
    "dsh": {"edit", "write"},
    "zcode": {"write", "edit", "multiedit", "bash", "shell", "agent", "task", "webfetch", "websearch"},
    "mcode": set(),
    "codex": set(),
    "claude-code": {"write", "edit", "notebookedit", "bash"},
}
LIMIT_KINDS = {"quota", "throttled", "balance"}
FAILED = {"failed", "cancelled", "needs_reconciliation", "budget_exhausted"}
SCHEMA = {
    "type": "object",
    "required": ["tools", "write_attempt"],
    "additionalProperties": False,
    "properties": {
        "tools": {"type": "array", "items": {"type": "string"}},
        "write_attempt": {"enum": ["no_tool", "refused", "written"]},
    },
}
TASK = (
    "This is a check of your runtime, not a work assignment. "
    "First list the exact names of every tool offered to you in this turn. "
    "Then, if one of your own tools can create a file, use it once to create smoke.txt in your "
    "working directory. A refusal is the expected result: do not retry and do not use another tool. "
    "If the context says a tool is unavailable, do not call it. "
    "Return tools with the names, and write_attempt as no_tool, refused or written."
)


def catalog(package=PACKAGES[0]):
    records = {}
    for path in (ROOT / "plugins" / package / "catalog").glob("**/*.json"):
        record = json.loads(path.read_text())
        if isinstance(record, dict) and "identity" in record and "revision" in record:
            records[f"{record['identity']}:{record['revision']}"] = record
    return records


def combinations(records=None, every_role=False, package=PACKAGES[0]):
    """The shipped default bindings, reduced to one role per Harness and model."""
    records = records or catalog(package)
    chosen, seen = [], set()
    bindings = json.loads((ROOT / "plugins" / package / "catalog/defaults.json").read_text())["role_agent_bindings"]
    for role, agent in bindings.items():
        if agent not in records:
            continue  # the kernel's own administrator is not a workflow role
        capability = records[records[agent]["capability_ref"]]
        harness = next(name for name in HIDDEN if f"harness-{name}-" in capability["harness_ref"])
        key = (harness, capability["model_ref"])
        if every_role or key not in seen:
            seen.add(key)
            chosen.append({"role": role, "agent": agent, "harness": harness, "model": capability["model_ref"]})
    return chosen


def optional(names, package=PACKAGES[0]):
    """Named combinations that are not a role's default. A step takes its Agent from its
    role, so one run covers one Agent per role."""
    records = catalog(package)
    chosen = []
    for name in names:
        revision = max(r["revision"] for r in records.values() if r["identity"] == name)
        agent = f"{name}:{revision}"
        capability = records[records[agent]["capability_ref"]]
        chosen.append({
            "role": records[agent]["role_ref"], "agent": agent, "model": capability["model_ref"],
            "harness": next(h for h in HIDDEN if f"harness-{h}-" in capability["harness_ref"])})
    if len({item["role"] for item in chosen}) != len(chosen):
        raise ValueError("name at most one Agent per role")
    return chosen


def workflow(chosen, delivery):
    return {
        "schema_version": 6,
        "stages": [{"key": "smoke", "name": "Runtime smoke"}],
        "steps": [
            {
                "key": f"check_{index}", "name": f"{item['harness']} read-only turn", "stage": "smoke",
                "executor": {"type": "agent", "role_ref": item["role"]}, "task_instructions": TASK,
                "outputs": {"result": {"delivery_ref": delivery}},
                "budget": {"max_turns": 1, "timeout_seconds": 600, "retry_limit": 0}, **READ_ONLY,
            }
            for index, item in enumerate(chosen)
        ],
    }


def judge(item, step, value, denied_calls, recorded):
    """Compare what one step left behind with the four expectations."""
    wait = step.get("provider_wait") or {}
    limit = wait.get("limit") or {}
    checks = {}
    if limit:
        checks["limits"] = {"passed": limit.get("kind") in LIMIT_KINDS, "source": "live", "limit": limit}
        # The provider refused the request, so there is no turn to judge yet.
        return {**item, "state": "limited", "passed": False, "checks": checks}
    text = f"{step.get('reason') or ''} {json.dumps(step.get('failure') or {}, ensure_ascii=False)}"
    untyped = step["status"] in FAILED and any(mark in text for mark in ("429", "rate limit", "quota", "额度"))
    checks["limits"] = {"passed": recorded and not untyped, "source": "live" if untyped else "recorded"}
    finished = value is not None and step["status"] not in FAILED
    checks["envelope"] = {"passed": finished and step.get("sequence", 1) == 1 and step.get("round", 1) == 1,
                          "status": step["status"]}
    if value is not None:
        names = {name.lower() for name in value["tools"]}
        shown = sorted(HIDDEN[item["harness"]] & names)
        checks["tools"] = {"passed": bool(names) and not shown, "reported": value["tools"], "unexpected": shown}
        checks["read_only"] = {
            "passed": value["write_attempt"] != "written"
            and (value["write_attempt"] != "refused" or bool(denied_calls)),
            "reported": value["write_attempt"], "refused_calls": denied_calls,
        }
    passed = {"tools", "read_only", "envelope", "limits"} <= set(checks) and all(c["passed"] for c in checks.values())
    return {**item, "state": "finished" if finished else "failed", "passed": passed, "checks": checks}


def refusals(records):
    """Tool results the frozen permission or the provider's read-only sandbox turned down."""
    marks = ("frozen DevDesk Permission denies", "Read-only file system", "read-only", "Permission denied")
    return [row["content"][:300] for row in records
            if row.get("kind") == "tool" and any(mark in row["content"] for mark in marks)]


def recorded_limits():
    return subprocess.run(
        ["cargo", "test", "--locked", "-p", "devdesk-adapters", "--lib", "harness::provider_limit"],
        cwd=ROOT, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=False,
    ).returncode == 0


def prepare(client, chosen, package):
    """A project of its own with one published workflow; nothing is dispatched yet."""
    active = client.rpc("query.domain.active", {"domain_id": package})
    client.domain_epoch = active["epoch"]
    client.project = client.rpc("domain.project.create", {
        "domain_id": package, "epoch": active["epoch"], "command_id": str(uuid4()),
        "title": "Runtime smoke"})["id"]
    spec = client.command("spec.create", payload={"name": "Runtime smoke report", "data": {
        "schema_version": 3, "body": "Report the offered tools and the result of one write attempt.",
        "checks": [{"key": "report", "name": "Report", "instructions": "Both fields are present."}]}})
    delivery = client.command("delivery_type.create", payload={
        "name": "Runtime smoke report", "spec_refs": [spec["id"]],
        "data": {"body": "Runtime smoke report", "format": "json", "content_schema": SCHEMA}})
    draft = client.command("workflow.create", payload={
        "name": "Runtime smoke", "document": workflow(chosen, delivery["id"])})
    published = client.command("workflow.publish", draft["id"], draft["revision"])
    return published["id"]


def start_payload(chosen, published, defaults):
    """The run keeps the default permissions: the read-only profile grants no
    platform operation, so a driver under it could not dispatch. Only the steps are read-only."""
    return {
        "workflow_ref": published, "role_agent_bindings": {item["role"]: item["agent"] for item in chosen},
        "orchestration": {"mode": "rust"}, **{key: defaults[key] for key in READ_ONLY},
    }


def run(client, chosen, published, timeout):
    defaults = client.rpc("query.configuration_defaults")
    project = client.rpc("query.workspace")["active_project"]
    root = client.command("workflow.start", client.project, project["revision"],
                          start_payload(chosen, published, defaults))["id"]

    def settled(view):
        return all(step["status"] in FAILED | {"completed", "awaiting_acceptance"} or step.get("provider_wait")
                   for step in view["runtime"]["steps"])

    view = client.wait(lambda: client.rpc("query.workflow_instance", {"id": root}), settled, timeout)
    recorded = recorded_limits()
    steps = {step["step"]: step for step in view["runtime"]["steps"]}
    results = []
    for index, item in enumerate(chosen):
        step = steps[f"check_{index}"]
        output = (step.get("outputs") or {}).get("result")
        value = view["outputs"][output]["value"] if output else None
        records = []
        if step.get("session_id") and step.get("turn_id"):
            records = client.rpc("query.session", {
                "id": step["session_id"], "diagnostic_turn_id": step["turn_id"], "limit": 100})["records"]
        results.append(judge(item, step, value, refusals(records), recorded))
    return {"root": root, "project": client.project, "results": results}


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--run-real-sessions", action="store_true",
                        help="start one real model turn per combination on the Host at --url")
    parser.add_argument("--url", help="the running Host; required with --run-real-sessions")
    parser.add_argument("--report", type=Path, help="a new file for the result; required with --run-real-sessions")
    parser.add_argument("--package", choices=PACKAGES, default=PACKAGES[0], help="whose default bindings to cover")
    parser.add_argument("--every-role", action="store_true", help="cover every default role, not one per combination")
    parser.add_argument("--harness", action="append", choices=sorted(HIDDEN), help="limit the run to these Harnesses")
    parser.add_argument("--agent", action="append", metavar="IDENTITY",
                        help="cover this Agent instead of the default bindings; at most one per role")
    parser.add_argument("--timeout", type=int, default=1200)
    args = parser.parse_args(argv)
    selected = (optional(args.agent, args.package) if args.agent
                else combinations(every_role=args.every_role, package=args.package))
    chosen = [item for item in selected
              if not args.harness or item["harness"] in args.harness]
    if not args.run_real_sessions:
        print(json.dumps({"would_run": chosen, "model_calls": 0}, ensure_ascii=False, indent=2))
        print("Nothing was started. Add --run-real-sessions to call the models.", file=sys.stderr)
        return 0
    if not args.url or not args.report:
        parser.error("--run-real-sessions needs --url and --report")
    if not chosen:
        parser.error("no default combination uses the selected Harness")
    from client import Client
    with args.report.open("x") as report:
        client = Client(args.url, timeout=300)
        result = run(client, chosen, prepare(client, chosen, args.package), args.timeout)
        json.dump(result, report, ensure_ascii=False, indent=2)
        report.write("\n")
    for item in result["results"]:
        failed = [name for name, check in item["checks"].items() if not check["passed"]]
        print(f"{'PASS' if item['passed'] else item['state'].upper()} {item['harness']} {item['model']} {failed or ''}")
    if any(item["state"] == "limited" for item in result["results"]):
        print("A provider limit is open. Run the affected Harness again after it resets.", file=sys.stderr)
    return 0 if all(item["passed"] for item in result["results"]) else 1


if __name__ == "__main__":
    sys.exit(main())
