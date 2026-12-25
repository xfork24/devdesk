"""No Host and no load. Validate the gate, evidence matching and metric names."""

import json
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import host_tuning_compare as compare


class Comparison(unittest.TestCase):
    def test_busy_machine_records_evidence_and_stops(self):
        row = {"idle": 90, "load": [2, 2, 2], "builders": [], "free_gib": 30}
        self.assertTrue(compare.quiet(row))
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "samples.jsonl"
            for change in (
                {"idle": 10},
                {"load": [9, 5, 5]},
                {"builders": ["rustc"]},
                {"free_gib": 1},
            ):
                with (
                    patch.object(compare, "observe", return_value=row | change),
                    self.assertRaises(SystemExit),
                ):
                    compare.gate(path, 0)
            self.assertEqual(len(path.read_text().splitlines()), 4)

    def test_incomplete_pairs_do_not_affect_the_median(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)

            def record(case, revision, n, value):
                path = root / f"{case}-{revision}-{n}"
                path.mkdir()
                compare.save(
                    path / "ok.json",
                    {
                        "case": case,
                        "rev": revision,
                        "round": n,
                        "metrics": {"ms": value, "empty": 0},
                    },
                )

            for n, base, candidate in [(1, 11, 8), (2, 10, 7), (3, 5, 9)]:
                record("hot", "before", n, base)
                record("hot", "after", n, candidate)
                record("hot-one", "after", n, 4)
            record("hot", "before", 4, 999)
            compare.report(root)
            result = json.loads((root / "comparison.json").read_text())
            self.assertEqual(result["hot"]["rounds"], [1, 2, 3])
            self.assertEqual(result["hot"]["metrics"]["ms"]["change_percent"], -20)
            self.assertIsNone(result["hot"]["metrics"]["empty"]["change_percent"])
            self.assertEqual(result["hot-one"]["metrics"]["ms"]["change_percent"], -50)
            self.assertIn("-20.00%", (root / "comparison.md").read_text())

    def test_workflow_and_lock_samples_are_separate(self):
        sample = {"p95_ms": 4, "p99_ms": 8}
        row = {
            "committed_work_per_second": {"workflow_state_commits": 3},
            "storage_trace": {
                "per_request_stage_totals": {"write": {"sqlite.busy_wait": sample}}
            },
            "dependency_accept_to_dispatch": sample,
            "read": sample,
            "write": sample,
            "host_rss_peak_kib": 10,
            "max_wal_bytes": 11,
        }
        metrics = dict(compare.metrics("ten-20", row))
        self.assertEqual(metrics["state_commits_per_second"], 3)
        self.assertEqual(metrics["write.sqlite.busy_wait.p95_ms"], 4)
        self.assertEqual(metrics["write.p99_ms"], 8)

    def test_worker_and_service_metrics_are_per_package(self):
        sample = {"p95_ms": 5, "p99_ms": 7}
        row = {"new_workers_mixed": 3, "mixed": {}}
        for name in compare.services.DOMAINS:
            summary = {
                "client": sample,
                "server": {"queue": sample, "execute": sample},
                "rps": 2,
                "arrivals_during_hot_backlog": 1,
            }
            row["mixed"][name] = summary
            for prefix in ("first-", "solo-"):
                row[prefix + name] = {name: summary}
        metrics = dict(compare.metrics("services", row))
        self.assertEqual(metrics["mixed.bench-quick.queue.p99_ms"], 7)
        self.assertEqual(metrics["new_workers_mixed"], 3)


if __name__ == "__main__":
    unittest.main()
