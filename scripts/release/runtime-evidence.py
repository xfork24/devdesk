#!/usr/bin/env python3
"""Report runtime evidence for a release commit. Never publish or approve a release."""
import argparse
from datetime import datetime, timezone
import json
from pathlib import Path
import re
import subprocess


def expected(workflow, nightly):
    suites, recovery = workflow.split("\n  nightly:\n")
    jobs = {"Host and store", "Linux deployment", "Required runtime suites"}
    for section in [suites, recovery] if nightly else [suites]:
        groups = re.findall(r"^ +- group: ([\w-]+)$", section, re.M)
        if not groups:
            raise ValueError("Missing runtime matrix")
        jobs.update(groups)
    return jobs


def assess(repo, sha, workflow, runs, jobs, now, max_hours=None):
    result = {}
    for category, events in (("main", ["push"]), ("recovery", ["schedule", "workflow_dispatch"])):
        selected = [run for run in runs if run["event"] in events and run["head_sha"] == sha
                    and run["head_branch"] == "main"
                    and (run.get("head_repository") or {}).get("full_name") == repo]
        if not selected:
            result[category] = {"status": "missing"}
            continue
        run = max(selected, key=lambda item: (item["run_number"], item["run_attempt"]))
        attempt = run["run_attempt"]
        required = expected(workflow, category == "recovery")
        observed = {job["name"]: job["conclusion"] for job in jobs(run["id"], attempt)
                    if job["head_sha"] == sha and job["run_attempt"] == attempt}
        missing = sorted(required - observed.keys())
        failed = sorted(job for job in required & observed.keys() if observed[job] != "success")
        age = (now - datetime.fromisoformat(run["created_at"].replace("Z", "+00:00"))).total_seconds()
        status = "passed"
        if run["status"] != "completed":
            status = "in_progress"
        elif run["conclusion"] != "success" or missing or failed:
            status = "incomplete"
        elif age < 0 or (max_hours is not None and age > max_hours * 3600):
            status = "stale"
        result[category] = dict(status=status, run=run["id"], attempt=attempt,
                                age_hours=round(age / 3600, 2), missing=missing, failed=failed)
    return dict(repository=repo, revision=sha, max_hours=max_hours, results=result)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repository", required=True)
    parser.add_argument("--revision", required=True)
    parser.add_argument("--max-hours", type=int)
    args = parser.parse_args()
    if not re.fullmatch(r"[0-9a-f]{40}", args.revision) or not re.fullmatch(
            r"[\w.-]+/[\w.-]+", args.repository):
        parser.error("Expected owner/repository and full commit SHA")
    if args.max_hours is not None and args.max_hours <= 0:
        parser.error("Expected positive max-hours")

    def get(path, key):
        endpoint = f"repos/{args.repository}/actions/{path}"
        pages = json.loads(subprocess.check_output(["gh", "api", "--paginate", "--slurp", endpoint]))
        return [item for page in pages for item in page[key]]

    workflow = (Path(__file__).resolve().parents[2] / ".github/workflows/runtime.yml").read_text()
    runs = get(f"workflows/runtime.yml/runs?head_sha={args.revision}&per_page=100", "workflow_runs")
    report = assess(args.repository, args.revision, workflow, runs,
                    lambda run, attempt: get(f"runs/{run}/attempts/{attempt}/jobs?per_page=100", "jobs"),
                    datetime.now(timezone.utc), args.max_hours)
    print(json.dumps(report, indent=2))


if __name__ == "__main__":
    main()
