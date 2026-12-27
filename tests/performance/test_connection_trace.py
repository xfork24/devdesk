"""Offline classification only. No Host, clients or dataset are started."""
import json
import tempfile
import unittest
from pathlib import Path

from joint_frontends import frontend_methods, storage_trace
from scheduling_evidence import scenarios


class ConnectionTrace(unittest.TestCase):
    def test_historical_errors_retries_and_admission_timeouts_are_distinct(self):
        rows = []
        lines = []

        def sample(error=None, code=None, native=(), **counters):
            request = len(rows)
            rows.append({"host_request_id": request, "label": "read",
                         "error": {"message": error} if error else None})
            lines.append(json.dumps({"method": "query.workspace", "request_id": request,
                                     "error_code": code, "measurement": {
                                         "sqlite_errors": [{"extended": n, "primary": n & 255} for n in native],
                                         "counters": {"sqlite." + k: v for k, v in counters.items()},
                                         "spans": {}}}))

        sample("database is locked", "storage")
        sample("数据库连接预算已用尽", "storage_busy")
        sample(native=(261,), read_retry=1, read_retry_success=1)
        sample("database is locked", "storage", (5, 773), read_retry=1, read_lock_final=1)
        sample("database table is locked", "storage", (262,), read_lock_final=1)
        lines.append(lines[-1])
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp)
            (path / "server.log").write_text("\n".join(lines))
            report = storage_trace(path, rows, False)
        self.assertEqual(report["matched_offered_requests"], 5)
        self.assertEqual(report["storage_busy"], 1)
        self.assertEqual(report["lock_failures_by_method"], {"query.workspace": 3})
        self.assertEqual(report["first_lock_extended"], {"unknown": 1, "261": 1, "5": 1, "262": 1})
        self.assertEqual(report["sqlite_locks"], {
            "retried_requests": 2, "retry_success": 1, "affected_requests": 4,
            "failed_requests": 3, "read_failures": 3,
            "final_extended": {"unknown": 1, "773": 1, "262": 1}})

    def test_transport_residual_uses_matching_foreground_request_not_percentile_subtraction(self):
        rows = [dict(host_request_id=i, label=label, ms=ms)
                for i, label, ms in [(1, "read", 9), (2, "read", 11), (3, "observe", 90)]]
        lines = [json.dumps(dict(request_id=i, method="query.workspace", request_ms=ms,
                                 measurement=dict(spans={"catalog.build": dict(calls=1, total_ms=1)})))
                 for i, ms in [(2, 10), (1, 3), (3, 20)]]
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp)
            (path / "server.log").write_text("\n".join(lines))
            report = storage_trace(path, rows, False)
        self.assertEqual(report["rpc_by_method"]["query.workspace"]["round_trip_minus_host"]["p95_ms"], 6)
        self.assertEqual(report["catalog_by_method"]["query.workspace"]["catalog.build"], 2)

    def test_comparison_matrices_keep_the_active_counts_fixed(self):
        full = frontend_methods("mixed")
        workbenches = frontend_methods("workspace")
        rest = frontend_methods("exclude-workspace")
        self.assertEqual(len(workbenches), 2)
        self.assertEqual(sorted(full), sorted(workbenches + rest))
        cases = list(scenarios(connections=True))
        self.assertEqual(len(cases), 12)
        for p in (10, 50, 100):
            self.assertEqual({(c["active-projects"], c["roots-per-project"], c["clients"])
                              for c in cases if c["projects"] == p},
                             {(a, r, n) for a, r in ((2, 2), (10, 4)) for n in (0, 100)})
