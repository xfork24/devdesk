"""A candidate cannot inherit green jobs from a fork, another SHA or another run attempt."""
from datetime import datetime, timezone
from pathlib import Path
from runpy import run_path
import unittest

ROOT = Path(__file__).resolve().parents[2]
EVIDENCE = run_path(ROOT / "scripts/release/runtime-evidence.py")
WORKFLOW = (ROOT / ".github/workflows/runtime.yml").read_text()
RUN = dict(head_sha="a", head_branch="main", head_repository={"full_name": "org/repo"},
           event="push", id=10, run_number=11, run_attempt=2, created_at="2026-01-01T00:00:00Z",
           conclusion="success", status="completed")


def report(runs, change=None, hours=None):
    def jobs(run, attempt):
        for name in EVIDENCE["expected"](WORKFLOW, True):
            row = dict(head_sha="a", run_attempt=attempt, name=name, conclusion="success")
            if name == "Linux deployment" and change:
                row.update(change)
            yield row

    return EVIDENCE["assess"]("org/repo", "a", WORKFLOW, runs, jobs,
                              datetime(2026, 1, 2, tzinfo=timezone.utc), hours)["results"]


class Evidence(unittest.TestCase):
    def test_ownership(self):
        for patch in ({"head_branch": "other"}, {"head_sha": "b"}, {"head_repository": None},
                      {"head_repository": {"full_name": "fork/repo"}}, {"event": "pull_request"}):
            self.assertEqual(report([{**RUN, **patch}])["main"]["status"], "missing")
        self.assertEqual(report([RUN])["recovery"]["status"], "missing")

    def test_exact_attempt(self):
        for patch in ({"conclusion": "failure"}, {"run_attempt": 1}, {"head_sha": "b"}):
            self.assertEqual(report([RUN], patch)["main"]["status"], "incomplete")
        rerun = {**RUN, "run_attempt": 3, "status": "queued"}
        self.assertEqual(report([rerun, RUN])["main"]["status"], "in_progress")

    def test_nightly(self):
        nightly = {**RUN, "event": "schedule"}
        self.assertEqual(report([RUN, nightly])["recovery"]["status"], "passed")
        self.assertEqual(report([nightly], hours=12)["recovery"]["status"], "stale")
        self.assertIn("saga-recovery", EVIDENCE["expected"](WORKFLOW, True))


if __name__ == "__main__":
    unittest.main()
