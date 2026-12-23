"""The smoke probe stays idle without its flag and judges recorded results correctly."""

import contextlib
import io
import json
import sys
import unittest
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
import probe_default_combinations as probe

ITEM = {"role": "r:1", "agent": "a:1", "harness": "pi", "model": "m:1"}
DONE = {"status": "completed", "sequence": 1, "round": 1}


class Idle(unittest.TestCase):
    def test_nothing_starts_without_the_flag(self):
        out = io.StringIO()
        with (
            patch.object(probe.subprocess, "run", side_effect=AssertionError("started a process")),
            patch("urllib.request.build_opener", side_effect=AssertionError("contacted a Host")),
            contextlib.redirect_stdout(out),
            contextlib.redirect_stderr(io.StringIO()),
        ):
            self.assertEqual(probe.main([]), 0)
        self.assertEqual(json.loads(out.getvalue())["model_calls"], 0)

    def test_the_flag_needs_a_host_and_a_report(self):
        with contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
            probe.main(["--run-real-sessions"])

    def test_every_shipped_default_harness_is_covered_once(self):
        chosen = probe.combinations()
        keys = [(c["harness"], c["model"]) for c in chosen]
        self.assertEqual(len(keys), len(set(keys)))
        every = {(c["harness"], c["model"]) for c in probe.combinations(every_role=True)}
        self.assertEqual(set(keys), every)
        document = probe.workflow(chosen, "report:1")
        self.assertEqual(len(document["steps"]), len(chosen))
        for step in document["steps"]:
            self.assertEqual(step["budget"]["max_turns"], 1)
            self.assertIn("read-only", step["harness_permission_ref"])
        profiles = probe.ROOT / "kernel/core/permissions/profiles"
        for reference in probe.READ_ONLY.values():
            self.assertTrue((profiles / (reference.replace(":", "-v") + ".json")).is_file(), reference)


    def test_either_package_can_be_covered(self):
        roles = {item["role"].split(".")[0] for item in probe.combinations(every_role=True, package="domain-onboarding")}
        self.assertEqual(roles, {"domain-onboarding"})

    def test_the_run_keeps_the_control_its_driver_needs(self):
        """A read-only profile grants no platform operation, so a run under it never dispatches."""
        defaults = {"harness_permission_ref": "run-harness:1", "sandbox_permission_ref": "run-sandbox:1"}
        payload = probe.start_payload([ITEM], "workflow:1", defaults)
        self.assertEqual(payload["harness_permission_ref"], "run-harness:1")
        self.assertEqual(payload["sandbox_permission_ref"], "run-sandbox:1")
        self.assertEqual(payload["role_agent_bindings"], {"r:1": "a:1"})
        profile = probe.ROOT / "kernel/core/permissions/profiles/builtin-permission-harness-read-only-v2.json"
        self.assertNotIn("platform", json.loads(profile.read_text())["data"]["policy"])


class Judging(unittest.TestCase):
    def judge(self, value=None, step=None, denied=(), harness="pi", recorded=True):
        value = value or {"tools": ["read", "devdesk_spec_lint"], "write_attempt": "no_tool"}
        return probe.judge({**ITEM, "harness": harness}, step or DONE, value, list(denied), recorded)

    def test_a_clean_turn_passes(self):
        self.assertTrue(self.judge()["passed"])

    def test_a_visible_write_tool_fails_where_it_can_be_hidden(self):
        value = {"tools": ["read", "write"], "write_attempt": "no_tool"}
        self.assertEqual(self.judge(value)["checks"]["tools"]["unexpected"], ["write"])
        self.assertTrue(self.judge(value, harness="mcode")["passed"])

    def test_a_refusal_needs_its_tool_result_and_a_written_file_fails(self):
        refused = {"tools": ["bash"], "write_attempt": "refused"}
        self.assertFalse(self.judge(refused, harness="dsh")["passed"])
        self.assertTrue(self.judge(refused, harness="dsh", denied=["Read-only file system"])["passed"])
        written = {"tools": ["bash"], "write_attempt": "written"}
        self.assertFalse(self.judge(written, harness="dsh")["checks"]["read_only"]["passed"])

    def test_a_corrected_envelope_is_not_a_first_turn_success(self):
        self.assertFalse(self.judge(step={**DONE, "sequence": 2})["checks"]["envelope"]["passed"])

    def test_a_limit_must_be_typed(self):
        wait = {"status": "running", "provider_wait": {"limit": {"kind": "quota"}}}
        limited = probe.judge(ITEM, wait, None, [], True)
        self.assertEqual((limited["state"], limited["checks"]["limits"]["passed"]), ("limited", True))
        untyped = {"status": "failed", "reason": "429 too many requests", "failure": None}
        failed = probe.judge(ITEM, untyped, None, [], True)
        self.assertFalse(failed["checks"]["limits"]["passed"])
        self.assertFalse(failed["passed"])


if __name__ == "__main__":
    unittest.main()
