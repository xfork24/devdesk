"""The trace report averages the slow requests and fails on a request it cannot explain."""
import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

SCRIPT = Path(__file__).with_name("trace_report.py")


def measurement(spans, transactions=(), total_ms=1.0):
    return {"total_ms": total_ms,
            "spans": {name: {"calls": 1, "total_ms": value} for name, value in spans.items()},
            "transactions": [{"transaction_ms": value} for value in transactions],
            "transactions_omitted": 0}


def request(identity, method, request_ms, spans, transactions=()):
    return {"type": "performance", "request_id": identity, "method": method,
            "request_ms": request_ms, "measurement": measurement(spans, transactions)}


def client(identity, method, ms):
    return {"method": method, "host_request_id": str(identity), "ms": ms}


HOST = [
    request(0, "context.update", 30.0, {"rpc.dispatch": 20.0, "resource.commit": 10.0}, [4.0]),
    request(1, "context.update", 50.0, {"rpc.dispatch": 40.0}, [8.0]),
    request(2, "context.update", 1.0, {"rpc.dispatch": 1.0}, [1.0]),
    request(3, "query.history", 2.0, {"rpc.dispatch": 2.0}),
    {"type": "performance", "context": "scheduler_stage", "stage": "global:stage:delivery",
     "measurement": measurement({"resource.read": 3.0}, [20.0], total_ms=7.0)},
    *({"type": "performance", "context": "scheduler_stage", "stage": f"{project}:stage:8",
       "measurement": measurement({}, total_ms=total)}
      for project, total in (("207bd893-773b-426a-8d77-c44746f57a04", 2.0),
                             ("dd58cbc6-355e-4aa2-b36b-53bf08773872", 4.0))),
    {"type": "performance", "context": "workflow_tick", "trigger": "timer",
     "measurement": measurement({"scheduler.poll": 5.0}, total_ms=6.0)},
    {"type": "performance", "context": "event_stream", "action": "admitted"},
    {"type": "performance", "context": "events_shared_read",
     "measurement": {"total_ms": 1.0, "spans": {},
                     # The database stayed busy: no transaction, so no duration.
                     "transactions": [{"outcome": "begin_failed", "attempt_ms": 25.0}]}},
]
CLIENTS = [
    client(0, "context.update", 45.0),
    client(1, "context.update", 65.0),
    client(2, "context.update", 40.0),
    client(3, "query.history", 3.0),
]


class TraceReportTest(unittest.TestCase):
    def report(self, host, clients):
        with tempfile.TemporaryDirectory() as directory:
            log = "running 1 test\n" + "".join(json.dumps(row) + "\n" for row in host)
            (Path(directory) / "server.log").write_text(log)
            (Path(directory) / "rpc.jsonl").write_text(
                "".join(json.dumps(row) + "\n" for row in clients))
            done = subprocess.run([sys.executable, "-B", str(SCRIPT), directory],
                                  capture_output=True, text=True, check=False)
        return done.returncode, done.stdout + done.stderr

    def test_averages_segments_of_requests_slower_than_40_ms_by_method(self):
        code, output = self.report(HOST, CLIENTS)
        self.assertEqual(code, 0, output)
        self.assertIn("4 requests, 4 with a Host record", output)
        slow = output.split("== scheduling")[0]
        self.assertIn("context.update: 2 of 3 slow, client 55.0 ms, host 40.0 ms", slow)
        self.assertRegex(slow, r"rpc\.dispatch +30\.0")
        # A segment one of the two requests never entered counts as zero there.
        self.assertRegex(slow, r"resource\.commit +5\.0")
        self.assertNotIn("query.history", slow)

    def test_lists_each_scheduling_stage_and_write_transaction_percentiles(self):
        code, output = self.report(HOST, CLIENTS)
        self.assertEqual(code, 0, output)
        self.assertIn("global:stage:delivery: 1 runs, total 7.0 ms", output)
        self.assertIn("workflow_tick: 1 runs, total 6.0 ms", output)
        # The same stage of two projects is one line.
        self.assertIn("project:stage:8: 2 runs, total 3.0 ms", output)
        self.assertRegex(output, r"rpc +count 3 +p50 4\.0 +p95 8\.0 +p99 8\.0")
        self.assertRegex(output, r"scheduling +count 1 +p50 20\.0")
        self.assertRegex(output, r"all +count 4 +p50 4\.0 +p95 20\.0 +p99 20\.0")
        self.assertIn("attempts that began no transaction: begin_failed 1", output)

    def test_fails_when_a_request_has_no_host_record(self):
        code, output = self.report(HOST, [*CLIENTS, client(9, "query.history", 50.0)])
        self.assertEqual(code, 1, output)
        self.assertIn("5 requests, 4 with a Host record", output)
        self.assertIn("query.history", output)

    def test_fails_on_a_request_that_never_got_a_host_id(self):
        lost = {"method": "context.update", "exception": "timeout", "ms": 30000.0}
        code, output = self.report(HOST, [*CLIENTS, lost])
        self.assertEqual(code, 1, output)

    def test_fails_on_a_run_without_trace_records(self):
        code, output = self.report([], CLIENTS)
        self.assertEqual(code, 1, output)


if __name__ == "__main__":
    unittest.main()
