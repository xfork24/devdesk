"""Latency quantiles from fixed cluster events. A request without its end is an error, not a shorter list."""
import contextlib
import io
import json
import tempfile
import unittest
from pathlib import Path

import cluster_latency


def row(request, revision, at, kind, status, step=0, due=None, node="a", scope="s"):
    return {"scope": scope, "scheduled_for": due, "event": {
        "request_id": request, "revision": revision, "time_ms": at, "type": kind, "status": status, "step": step, "node": node}}


def plain(request, accepted, started, completed, **options):
    return [row(request, 1, accepted, "request.accepted", "queued", **options),
            row(request, 2, started, "request.started", "running", **options),
            row(request, 3, completed, "request.completed", "completed", step=1, **options)]


class ClusterLatency(unittest.TestCase):
    def test_quantiles_of_fixed_events(self):
        rows = [event for i in range(1, 101) for event in plain(f"r{i}", 1000, 1000 + i, 2000 + 10 * i)]
        found = cluster_latency.measure(rows)
        self.assertEqual(found["accepted_to_started"], {"n": 100, "p50": 50, "p95": 95, "p99": 99, "max": 100})
        self.assertEqual(found["completion"], {"n": 100, "p50": 1500, "p95": 1950, "p99": 1990, "max": 2000})
        self.assertEqual(found["between_steps"], {"n": 0})
        self.assertEqual(found["requests"], {"completed": 100})

    def test_between_steps_counts_the_wait_for_a_place(self):
        rows = [row("r", 1, 0, "request.accepted", "queued"),
                row("r", 2, 10, "request.started", "running"),
                row("r", 3, 100, "request.progress", "queued", step=1),
                row("r", 4, 140, "request.started", "running", step=1),
                row("r", 5, 200, "interaction.required", "waiting_interaction", step=2),
                row("r", 6, 90_000, "interaction.resolved", "queued", step=2),
                row("r", 7, 90_025, "request.started", "running", step=2),
                row("r", 8, 90_100, "request.completed", "completed", step=3)]
        found = cluster_latency.measure(rows)
        self.assertEqual(found["between_steps"], {"n": 2, "p50": 25, "p95": 40, "p99": 40, "max": 40})
        self.assertEqual(found["accepted_to_started"]["max"], 10)

    def test_a_step_that_asked_to_wake_later_is_due_only_then(self):
        rows = [*plain("r", 0, 10, 0)[:2],
                row("r", 3, 100, "request.progress", "queued", step=1, due=5000),
                row("r", 4, 5030, "request.started", "running", step=1),
                row("r", 5, 5100, "request.completed", "completed", step=2)]
        self.assertEqual(cluster_latency.measure(rows)["between_steps"]["max"], 30)

    def test_steps_that_follow_in_one_run_are_measured_from_commit_to_commit(self):
        rows = [*plain("r", 0, 10, 0)[:2],
                row("r", 3, 50, "request.progress", "running", step=1),
                row("r", 4, 60, "effect.prepared", "running", step=1),
                row("r", 5, 110, "file.available", "running", step=2),
                row("r", 6, 130, "request.completed", "completed", step=3)]
        found = cluster_latency.measure(rows)
        self.assertEqual(found["between_steps"], {"n": 0})
        self.assertEqual(found["commit_to_commit"], {"n": 2, "p50": 20, "p95": 60, "p99": 60, "max": 60})

    def test_a_missing_completion_is_an_error(self):
        rows = [*plain("whole", 0, 1, 2), *plain("open", 0, 1, 2)[:2]]
        with self.assertRaisesRegex(ValueError, "没有完成事件.*open"):
            cluster_latency.measure(rows)

    def test_a_missing_event_in_between_is_an_error(self):
        first, _, last = plain("r", 0, 1, 2)
        with self.assertRaisesRegex(ValueError, "不连续.*r"):
            cluster_latency.measure([first, last])

    def test_no_event_at_all_is_an_error(self):
        with self.assertRaisesRegex(ValueError, "没有事件"):
            cluster_latency.measure([])

    def test_a_request_accepted_before_the_window_is_left_out_and_counted(self):
        found = cluster_latency.measure([*plain("whole", 0, 1, 2), *plain("old", 0, 1, 2)[1:]])
        self.assertEqual(found["accepted_to_started"]["n"], 1)
        self.assertEqual(found["accepted_before_window"], 1)

    def test_a_failed_request_has_ended_but_is_no_completion_sample(self):
        rows = [*plain("good", 0, 1, 20), *plain("bad", 0, 1, 900)[:2], row("bad", 3, 900, "request.failed", "failed")]
        found = cluster_latency.measure(rows)
        self.assertEqual(found["requests"], {"completed": 1, "failed": 1})
        self.assertEqual(found["completion"]["n"], 1)

    def test_the_same_request_name_in_two_scopes_is_two_requests(self):
        rows = [*plain("r", 0, 1, 20), *plain("r", 0, 3, 20, scope="other")]
        self.assertEqual(cluster_latency.measure(rows)["requests"], {"completed": 2})

    def test_a_long_wait_beside_a_free_place_is_named(self):
        rows = [*plain("busy", 0, 0, 10_000), *plain("late", 0, 16_000, 17_000)]
        self.assertEqual(cluster_latency.measure(rows, slots=1)["idle_waits"],
                         [{"request": "late", "from": 0, "waited_ms": 16_000, "free_ms": 6000}])
        self.assertEqual(cluster_latency.measure(rows[3:], slots=1)["idle_waits"][0]["free_ms"], 16_000)
        self.assertNotIn("idle_waits", cluster_latency.measure(rows))

    def test_the_command_reads_a_saved_window_and_reports_an_error_as_one_line(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "events.jsonl"
            path.write_text("".join(json.dumps(event) + "\n" for event in plain("r", 0, 7, 20)))
            with contextlib.redirect_stdout(io.StringIO()) as output:
                self.assertEqual(cluster_latency.main(["--events", str(path)]), 0)
            self.assertIn("受理到开始", output.getvalue())
            path.write_text(path.read_text().rsplit("\n", 2)[0] + "\n")
            with self.assertRaisesRegex(SystemExit, "没有完成事件"):
                cluster_latency.main(["--events", str(path)])

    def test_the_query_only_reads_and_starts_after_a_cursor(self):
        asked = []
        rows = cluster_latency.collect(lambda text: asked.append(text) or json.dumps(plain("r", 0, 1, 2)[0]), after=41)
        self.assertEqual(rows, plain("r", 0, 1, 2)[:1])
        self.assertTrue(asked[0].lstrip().startswith("SELECT"))
        self.assertIn("cursor>41", asked[0])


if __name__ == "__main__":
    unittest.main()
