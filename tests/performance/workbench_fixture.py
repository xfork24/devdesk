#!/usr/bin/env python3
"""Build a model-free workbench fixture on a Release Host and run the page benchmark on it.

The fixture holds two software-development projects, each with one Feature, plus a
configurable number of cancelled manual workflow runs as history, and a third project
whose Feature finished a workflow (see workbench_history.py). That one needs Docker with
the managed Pi Harness; its model is served by this script, so no real model is called.
With --browser it then runs workbench-navigation.mjs; the Host is stopped afterwards.
"""
from __future__ import annotations

import argparse
import base64
import json
from pathlib import Path
import subprocess
import sys
import time
import uuid

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "support"))
from workbench_release import Client, ROOT, start, stop  # noqa: E402
from workbench_history import benchmark_package, seed_history  # noqa: E402

DOMAIN = "software-development"
PROJECTS = ("devdesk-project-1", "devdesk-merge-recovery")
FEATURE_TITLE = "补齐健康检查响应的 Content-Length"


def install(api: Client, package: Path) -> int:
    archive = base64.b64encode(package.read_bytes()).decode()
    review = api.call("domain.review", archive=archive)
    installed = api.call("domain.install", archive=archive,
                         approved_review_digest=review["review_digest"])
    epoch = api.call("query.domain.active", domain_id=DOMAIN)["epoch"]
    api.call("domain.activate", digest=installed["digest"], epoch=epoch)
    return api.call("query.domain.active", domain_id=DOMAIN)["epoch"]


def create(api: Client, epoch: int, title: str) -> tuple[str, str]:
    project = api.call("domain.project.create", epoch=epoch, domain_id=DOMAIN, title=title,
                       command_id=str(uuid.uuid4()))["id"]
    feature = api.call("domain.entity.put", project_id=project, epoch=epoch,
                       entity_id=str(uuid.uuid4()), expected_revision=0,
                       type_ref=f"{DOMAIN}.feature:1",
                       data={"title": FEATURE_TITLE, "initial_requirement": "性能基准夹具"},
                       command_id=str(uuid.uuid4()))
    return project, feature["id"]


def run_history(api: Client, epoch: int, project: str, feature: str, runs: int) -> None:
    """Start and cancel a manual run `runs` times so the pages have execution history."""
    for _ in range(runs):
        entities = api.call("query.domain.entities", project_id=project, epoch=epoch,
                            types=[f"{DOMAIN}.feature:1"], limit=20)["records"]
        revision = next(row["revision"] for row in entities if row["id"] == feature)
        started = api.call("domain.workflow.start", epoch=epoch, project_id=project,
                           entity_id=feature, expected_revision=revision, mode="manual",
                           command_id=str(uuid.uuid4()))
        instance = api.call("query.workflow_instance", project_id=project, domain_epoch=epoch,
                            id=started["execution_id"])
        runtime = instance["runtime"]
        api.call("workflow.cancel", project_id=project, domain_epoch=epoch,
                 target=started["execution_id"], expected_revision=instance["record"]["revision"],
                 command_id=str(uuid.uuid4()),
                 payload={"plan_revision_id": runtime["active_plan_revision_id"],
                          "control_version": runtime["control_version"],
                          "reason": "performance fixture history"})
        wait_cancelled(api, epoch, project, started["execution_id"])


def wait_cancelled(api: Client, epoch: int, project: str, execution: str) -> None:
    """Cancellation is asynchronous, and a Feature accepts one unfinished root at a time."""
    until = time.monotonic() + 60
    while time.monotonic() < until:
        instance = api.call("query.workflow_instance", project_id=project, domain_epoch=epoch,
                            id=execution)
        if instance["runtime"]["status"] == "cancelled":
            return
        time.sleep(0.05)
    raise TimeoutError(f"{execution} was not cancelled within 60 seconds")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--host", type=Path, required=True)
    parser.add_argument("--web-dir", type=Path, required=True)
    parser.add_argument("--package", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--history", type=int, default=20, help="cancelled runs per Feature")
    parser.add_argument("--browser", action="store_true", help="run workbench-navigation.mjs")
    args = parser.parse_args()
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=False)
    began = time.perf_counter()
    process, origin = start(args.host.resolve(), output / "data", args.web_dir.resolve(), output)
    try:
        api = Client(origin, timeout=180)
        epoch = install(api, benchmark_package(args.package.resolve(), output / "package.zip"))
        owners = [create(api, epoch, title) for title in PROJECTS]
        for project, feature in owners:
            run_history(api, epoch, project, feature, args.history)
        (project, feature), (other_project, other_feature) = owners
        finished = seed_history(api, epoch)
        fixture = {"project": project, "feature": feature, "other_project": other_project,
                   "other_feature": other_feature, "history_per_feature": args.history,
                   "finished": finished, "seed_seconds": round(time.perf_counter() - began, 1)}
        (output / "fixture.json").write_text(json.dumps(fixture, indent=2) + "\n", encoding="utf-8")
        print(json.dumps(fixture, ensure_ascii=False))
        if args.browser:
            subprocess.run(["node", str(ROOT / "tests/performance/workbench-navigation.mjs"),
                            origin, str(output / "browser"), project, feature, other_project,
                            str(output / "fixture.json")],
                           cwd=ROOT, check=True)
    finally:
        stop(process)


if __name__ == "__main__":
    main()
