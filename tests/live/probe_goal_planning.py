"""Exercise real goal-only planning and recovery without supplying a workflow graph."""
import argparse
import json
from pathlib import Path
import shutil
import sys
import time
from uuid import uuid4

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tests/entrypoints"))
from domain_model_contract import Client, activate, build, install, sha256, start
from delivery_target import install_probe_auth, stop_probe_host

GOALS = [
    ("Sort the integers [4,1,4,2] in ascending order, preserving duplicates, and compute their sum. "
     "Deliver RESULT_A=<sum>;ORDER_A=<comma-separated sorted integers> as your final text. "
     "Do not publish or modify project configuration.",
     ["RESULT_A=11", "ORDER_A=1,2,4,4"]),
    ("Independently deduplicate the integers [8,2,8,5,2], sort the unique integers, and sum only the unique values. "
     "Have the report role check the calculation and deliver RESULT_B=<sum>;UNIQUE_B=<comma-separated unique integers>. "
     "Do not publish or modify project configuration.", ["RESULT_B=15", "UNIQUE_B=2,5,8"]),
]


def save(path, value):
    path.write_text(json.dumps(value, ensure_ascii=False, indent=2) + "\n")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--host", type=Path, required=True)
    parser.add_argument("--auth", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--timeout", type=int, default=600)
    parser.add_argument("--resume", action="store_true")
    args = parser.parse_args()
    out = args.out.resolve()
    assert args.resume == out.exists(), "Resume must use the original evidence directory"
    out.mkdir(parents=True, exist_ok=args.resume)
    host = out / "devdesk-host"
    if args.resume:
        assert sha256(host) == sha256(args.host.resolve()), "Resume must retain the original Host"
    else:
        shutil.copy2(args.host.resolve(), host)
    model = {
        "schema_version": 1,
        "domain": {"id": "acceptance-analysis", "version": "1.0.0", "revision": 1, "name": "Analysis acceptance"},
        "goal": True,
        "roles": {"calculate": "Calculate only from the supplied inputs and retain the original numbers.",
                  "report": "Check the supplied calculation and deliver the exact requested report."},
        "deliveries": {"note": {"name": "Calculation", "fields": {"text": "string"},
                                  "acceptance": "The result agrees with the input numbers."}},
        "bindings": {},
    }
    model_path = out / "model.json"
    if args.resume:
        identity = json.loads((out / "identity.json").read_text())
        archive = out / "package.zip"
        assert json.loads(model_path.read_text()) == model
        assert identity["archive_sha256"] == sha256(archive)
        assert identity["goals"] == json.loads(json.dumps(GOALS))
    else:
        save(model_path, model)
        _, archive = build(ROOT / "sdk/domain", model_path, out, "package")
        save(out / "identity.json", {"source": __file__, "host_sha256": sha256(host),
                                    "archive_sha256": sha256(archive), "model_sha256": sha256(model_path),
                                    "goals": GOALS, "preset_workflow": False, "real_model": True})
    launch = out / f"launch-{len(list(out.glob('launch-*')))}"
    launch.mkdir()
    process, origin = start(host, out / "data", None, launch)
    cleanup = None
    try:
        cleanup = install_probe_auth(out / "data", args.auth.resolve())
        api = Client(origin)
        api.call("runtime.prepare", provider="codex")
        if args.resume:
            active = api.call("query.domain.active")
            assert active["active"]["digest"] == sha256(archive)
            epoch = active["epoch"]
        else:
            package = install(api, archive)
            epoch = activate(api, package)
        active = api.call("query.domain.active")
        assert active["agent_workflows"] == [], "Goal-only package unexpectedly has a preset workflow"
        reports = []
        for index, (goal, expected) in enumerate(GOALS):
            saved = out / f"goal-{index}-start.json"
            previous_start = json.loads(saved.read_text()) if saved.exists() else None
            project = (previous_start["command"]["project_id"] if previous_start else
                       api.call("domain.project.create", epoch=epoch, title=f"Goal only {index}", command_id=uuid4().hex)["id"])
            scope = {"project_id": project, "domain_epoch": epoch}
            original = api.call("query.work_configuration", **scope, owner_id=project, view="start")
            assert original["configuration"] is None
            revision = api.call("query.workspace", **scope)["active_project"]["revision"]
            command = (previous_start["command"] if previous_start else
                       dict(project_id=project, epoch=epoch, user_request=goal,
                            expected_revision=revision, command_id=uuid4().hex))
            assert command["user_request"] == goal and command["epoch"] == epoch
            receipt = api.call("domain.workflow.start", **command)
            assert receipt["planning"]
            if previous_start:
                assert receipt == previous_start["receipt"]
            else:
                save(saved, {"command": command, "receipt": receipt})
            if index == 0 and not previous_start:
                stop_probe_host(process, None)
                launch = out / "launch-1"
                launch.mkdir()
                process, origin = start(host, out / "data", None, launch)
                api = Client(origin)
            assert api.call("domain.workflow.start", **command) == receipt
            deadline = time.monotonic() + args.timeout
            previous = None
            while time.monotonic() < deadline:
                view = api.call("query.orchestration", **scope, owner_id=project,
                                view="current", workspace_only=False)
                control = view["record"]["data"]
                root = control.get("root_instance_id")
                workflow = api.call("query.workflow_instance", **scope, id=root) if root else None
                state = [control["status"], workflow["runtime"]["status"] if workflow else None]
                if state != previous:
                    print(index, state, flush=True)
                    previous = state
                save(out / f"goal-{index}-controller.json", view)
                if workflow:
                    save(out / f"goal-{index}-workflow.json", workflow)
                if state[1] == "completed" and control["status"] == "closed":
                    break
                if control["status"] in ("failed", "needs_reconciliation", "budget_exhausted", "paused"):
                    raise RuntimeError(f"Goal {index} stopped: {control.get('reason', state)}")
                time.sleep(1)
            else:
                raise TimeoutError(f"Goal {index} did not finish")
            text = json.dumps(workflow["outputs"], ensure_ascii=False).replace(" ", "")
            assert all(token in text for token in expected), "Actual output did not satisfy the frozen goal"
            assert root == receipt["execution_id"]
            after = api.call("query.work_configuration", **scope, owner_id=project, view="start")
            assert after == original, "One execution changed the project's saved selection"
            sessions = {step["session_id"] for step in workflow["runtime"]["steps"] if step.get("session_id")}
            sessions.add(control["session_id"])
            for session in sessions:
                save(out / f"session-{session}.json", api.call("query.session", **scope, id=session))
            summary = api.call("query.project_workflow_summary", **scope, view="operations")
            task = next(task for task in summary["tasks"] if task["root_instance_id"] == root)
            assert task["mode"] == "agent_auto" and task["admission_id"]
            save(out / f"goal-{index}-summary.json", summary)
            pages, cursor, turns = [], None, set()
            while True:
                page = api.call("query.sessions", **scope, view="usage", root_instance_id=root,
                                limit=100, **({"cursor": cursor} if cursor else {}))
                assert not turns.intersection(turn["turn_id"] for turn in page["turns"])
                turns.update(turn["turn_id"] for turn in page["turns"])
                pages.append(page)
                assert page["scope_totals"] == pages[0]["scope_totals"]
                cursor = page["next_cursor"]
                if cursor is None:
                    break
            assert len(turns) == page["scope_totals"]["turn_count"] and turns
            save(out / f"goal-{index}-usage.json", pages)
            reports.append({"project": project, "root": root, "mode": task["mode"],
                            "plan": workflow["record"]["data"]["plan"]["document"], "sessions": sorted(sessions)})
        assert reports[0]["plan"] != reports[1]["plan"]
        save(out / "result.json", {"passed": True, "goals": reports, "planning_restart": True,
                                  "duplicate_roots": 0, "human_decisions": 0, "formal_business": False})
    finally:
        stop_probe_host(process, cleanup)


if __name__ == "__main__":
    main()
