"""Pure fixture and trace checks, without a Host or load generator."""
import json
import unittest

from joint_frontends import scheduling_shape, supply_gaps, validate_shape
from scheduling_evidence import scenarios, scheduler_trace


class SchedulerEvidence(unittest.TestCase):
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
