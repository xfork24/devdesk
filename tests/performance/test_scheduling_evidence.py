"""Pure fixture and trace checks, without a Host or load generator."""
import json
import unittest
import sqlite3
import tempfile
from pathlib import Path
import urllib.request
from unittest import mock

from joint_frontends import RpcTransport, dispatch_latency, scheduling_shape, supply_gaps, validate_shape
from scheduling_evidence import dispatch_phases, read_target, scenarios, scheduler_trace


class SchedulerEvidence(unittest.TestCase):
    def test_cutoff_includes_late_and_never_started_but_excludes_ambiguous_accepts(self):
        with tempfile.TemporaryDirectory() as root:
            path = Path(root) / 'project.sqlite3'
            with sqlite3.connect(path) as db:
                db.execute("CREATE TABLE source_definitions(reference,type,data)")
                db.execute("CREATE TABLE governance_records(id,type,data,created_at)")
                db.execute("INSERT INTO source_definitions VALUES ('w','workflow',?)",
                           (json.dumps(dict(steps=[dict(key="a"), dict(key="b", dependencies=["a"])])),))
                for i, start in enumerate([10, 30, None, 12]):
                    steps = [dict(step="a", id=str(i)), dict(step="b", id=f"b{i}", started=start)]
                    db.execute("INSERT INTO governance_records VALUES (?,'workflow_instance',?,0)",
                               (str(i), json.dumps(dict(workflow_ref="w", steps=steps))))
                    for _ in range(2 if i == 3 else 1):
                        db.execute("INSERT INTO governance_records VALUES ('d','workflow_decision',?,5)",
                                   (json.dumps(dict(operation="accept", execution_id=str(i))),))
            db.close()
            pending, unknown = [], []
            rows = dispatch_latency({"p": path}, 0, 20, pending, unknown)
            self.assertEqual([item["execution"] for item in unknown], ["b3"])
            self.assertEqual([row['ms'] for row in rows], [5])
            self.assertEqual(sorted(row['age_ms'] for row in pending), [15, 15])

    @mock.patch("http.client.HTTPConnection")
    def test_optional_transport_never_replays_a_write(self, factory):
        transport = RpcTransport(True)
        request = urllib.request.Request("http://localhost/rpc", b"{}")
        conn = factory.return_value
        response = conn.getresponse.return_value
        response.status = 200
        response.read.return_value = b'{"result":42}'
        conn.sock = None
        row = {"label": "read"}
        self.assertEqual(transport.exchange(request, row)["result"], 42)
        self.assertFalse(row["reused"])
        conn.sock = object()
        conn.getresponse.side_effect = ConnectionResetError()
        row = {"label": "write"}
        with self.assertRaises(ConnectionResetError):
            transport.exchange(request, row)
        self.assertTrue(row["reused"])
        self.assertEqual(conn.request.call_count, 2)
        conn.close.assert_called_once()
        transport.close()

    def test_pair_across_visits_and_unknown_boundaries(self):
        def run(project, start, duration):
            return json.dumps(dict(context="scheduler_stage", stage=project+":driver:workflow-driver:r:8",
                                   started_at_ms=start, measurement=dict(total_ms=duration)))
        def sample(a, b):
            return dict(project="a", instance="r", dependency_accept_field_ms=a, started_field_ms=b)
        result = dispatch_phases([run("b", 0, 50), run("a", 30, 10), run("a", 0, 10),
                                  run("a", 50, 8), run("a", 52, 3)],
                                 [sample(6, 32), sample(2, 8), sample(2, 18), sample(4, 53)], 0, 50)
        self.assertEqual(result["counts"], {"same_visit": 1, "adjacent": 1, "unknown": 2})
        self.assertEqual(result["between_visits_ms"]["p95"], 20)
        self.assertAlmostEqual(result["driver_slots"], 1.4)

    def test_independent_read_rotation(self):
        for p in (10, 50, 100):
            for k in (2, 7, 9):
                pairs = [read_target(i, 100, range(p), range(k), True) for i in range(p*k)]
                self.assertEqual(len(set(pairs)), p*k)
                self.assertEqual(read_target(101, 100, range(p), range(k), False), (2, 101 % k))

    def test_matrix_and_seed_identity(self):
        self.assertEqual(scheduling_shape(10), (2, 2))
        self.assertEqual(scheduling_shape(2, hot=True), (1, 4))
        self.assertEqual(len(list(scenarios())), 16)
        for case in scenarios():
            p, a, r = case["projects"], case["active-projects"], case["roots-per-project"]
            self.assertEqual(scheduling_shape(p, a, r), (a, r))
            fixture = {"projects": list(range(p)), "roots": [
                {"project_id": i, "id": (i, j)} for i in range(a) for j in range(r)]}
            validate_shape(fixture, p, a, r)
            fixture["roots"].pop()
            with self.assertRaises(RuntimeError):
                validate_shape(fixture, p, a, r)
        for args in [(1, 2, 1), (2, 0, 2), (10, 2, 3), (10, 1, 1, True)]:
            with self.assertRaises(ValueError):
                scheduling_shape(*args)

    def test_double_coverage_does_not_hide_a_missing_slot(self):
        rows = [{"slot": i, "start_ms": a, "end_ms": b}
                for i, a, b in [(0, 1, 7), (0, 4, 10), (1, 1, 4), (1, 6, 10)]]
        self.assertEqual(supply_gaps(rows, 2, 1, 10), [{"slot": 1, "start_ms": 4, "end_ms": 6}])
        self.assertEqual(supply_gaps(rows, 1, 1, 10), [])

    def test_worker_gap_is_root_local_and_async_refresh_is_counted_once(self):
        lines = [json.dumps({"started_at_ms": at, "context": "scheduler_stage", "stage": key,
                             "measurement": {"total_ms": 3, "spans": {span: {"total_ms": 2, "calls": 1}},
                                             "counters": {"scheduler.sql_vm_step": 2}}})
                 for at, key, span in [(0, "p:driver:a:8", "sqlite.read_pool_wait"),
                                       (1, "p:driver:a:8", "sqlite.read_pool_wait"),
                                       (2, "p:driver:b:8", "sqlite.read_pool_wait"),
                                       (4, "p:refresh", "read_model.scheduling_hints"),
                                       (10, "p:driver:a:8", "sqlite.read_pool_wait")]]
        observed = scheduler_trace([*lines, "{partial"], 1, 11)
        self.assertEqual(observed["driver_ms"]["n"], 3)
        self.assertEqual(observed["same_key_gap_ms"]["mean"], 6)
        self.assertEqual(observed["driver_read_checkouts"]["mean"], 1)
        self.assertEqual(observed["spans"]["read_model.scheduling_hints"]["calls"], 1)
        self.assertEqual(observed["counters"]["scheduler.sql_vm_step"], 8)
