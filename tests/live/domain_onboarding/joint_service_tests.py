"""Offline driver checks. Synthetic inputs cannot produce E2 or acceptance receipts."""

import json
import os
import subprocess
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

import rsi_e2_revision as correction
from engineering_host import glm_only
from joint_service import DSH, PI, harness_for_role, service_seed
from local_engineering_git import _test_environment
from rsi_e2 import policy
from rsi_e2_source import SUGGESTION, digest, suggestion


class IsolatedService(unittest.TestCase):
    def test_harness_matches_required_tool_isolation(self):
        for role in (
            "domain-onboarding.role.analyst:1",
            "domain-onboarding.role.architect:1",
            "domain-onboarding.role.engineer:1",
            "software-development.role-analyst:2",
            "software-development.role-architect:2",
            "software-development.role-developer:2",
        ):
            self.assertEqual(harness_for_role(role), DSH)
        for role in (
            "software-development.role-team-manager:2",
            "domain-onboarding.role.tester:1",
            "software-development.role-reviewer:2",
        ):
            self.assertEqual(harness_for_role(role), PI)

    def test_no_business_solution_in_seed(self):
        with tempfile.TemporaryDirectory() as scratch:
            path = service_seed(
                Path(scratch), SimpleNamespace(domain="lab", mixed=False, resume=False)
            )
            self.assertEqual(
                {str(f.relative_to(path)) for f in path.rglob("*") if f.is_file()},
                {
                    "tests/report.test.mjs",
                    "tests/contract.test.mjs",
                    ".devdesk/tests.json",
                    "README.md",
                },
            )
            subprocess.run(
                ["node", "--test"], cwd=path, check=True, capture_output=True
            )

    def test_structural_regression_catches_invalid_sdk_declarations(self):
        with tempfile.TemporaryDirectory() as scratch:
            path = service_seed(
                Path(scratch), SimpleNamespace(domain="lab", mixed=False, resume=False)
            )
            declaration = {
                "id": "lab",
                "version": "1.0.0",
                "runtime": {"handlers": {"lab.read": {}}},
                "businesses": [
                    {"id": "b", "services": [{"id": "lab.a", "version": 1}]}
                ],
                "services": [
                    {
                        "id": "lab.a",
                        "version": 1,
                        "handler": "lab.read",
                        "input_schema": {},
                        "output_schema": {},
                        "modes": ["none"],
                    }
                ],
            }

            def check(data):
                (path / "domain.json").write_text(json.dumps(data))
                return subprocess.run(
                    ["node", "--test"], cwd=path, capture_output=True, check=False
                ).returncode

            self.assertEqual(check(declaration), 0)
            for bad in (
                {"version": 1},
                {"upgrade": {"intent": None, "digest": None, "business": None}},
                {"runtime": {"handlers": {"lab.read": "read"}}},
                {"services": [dict(declaration["services"][0], modes=["site"])]},
            ):
                with self.subTest(change=bad):
                    self.assertNotEqual(check(declaration | bad), 0)

    def test_private_credentials_filter_and_isolated_git(self):
        with tempfile.TemporaryDirectory() as scratch:
            path = Path(scratch)
            source = path / "model"
            dest = path / "private"
            source.write_text(
                "GitHub-Access-Token=omitted\nGLM-API-Key=sample\nignored=unused\n"
            )
            glm_only(source, dest)
            self.assertEqual(dest.read_text(), "GLM-API-Key=sample\n")
            self.assertFalse(dest.stat().st_mode & 0o077)
            with patch.dict(
                os.environ,
                {
                    "GIT_DIR": "x",
                    "GIT_CONFIG_COUNT": "1",
                    "GITHUB_TOKEN": "x",
                    "GLM_API_KEY": "x",
                },
                clear=True,
            ):
                self.assertFalse(set(_test_environment()) & set(os.environ))

    def test_misattributed_suggestions_are_rejected(self):
        key = digest([None, "trial", "ticket", "q", "requester"])
        note = {
            "source_id": key,
            "kind": "human_suggestion",
            "digest": digest(SUGGESTION),
            "interaction_id": "q",
            "prompt_digest": "abc",
            "at": 10,
        }
        decision = {
            "interaction_id": "q",
            "role": "requester",
            "action": "answer",
            "subject": "requester",
            "at": 10,
            "prompt_digest": "abc",
        }
        trace = {
            "request_id": "ticket",
            "project_id": "trial",
            "feedback": {key: note},
            "decisions": [decision],
        }
        self.assertEqual(suggestion(trace)["source_id"], key)
        for broken in (
            {"request_id": "different"},
            {"project_id": "neighbour"},
            {"organization": "different"},
            {"decisions": [{**decision, "action": "approve"}]},
            {"feedback": {}},
            {"feedback": {key: {**note, "digest": digest("not the original")}}},
        ):
            with self.assertRaises((ValueError, AssertionError)):
                suggestion({**trace, **broken})

    def test_e2_recheck_freezes_source_and_no_contact_on_both_paths(self):
        rows = correction.cases()
        self.assertEqual(len(rows), 5)
        for idx, row in enumerate(rows):
            actual = {item["pointer"][1:]: item["equals"] for item in row["checks"]}
            self.assertEqual(actual["extra_check"], idx < 2)
            self.assertEqual(
                actual["decision"],
                ["pending", "verified", "ordinary", "ordinary", "ordinary"][idx],
            )
            self.assertFalse(actual["contact"])
            self.assertEqual(actual["visibility"], "project")
            self.assertEqual(actual["alternative"], "7" if idx == 0 else "-")
            for key in ("identifier", "source_ref", "check_key"):
                self.assertEqual(actual[key], row["inputs"]["scenario"][key])

    def test_e2_replay_uses_exact_authorized_receipt_and_never_rechecks(self):
        first = correction.cases()[0]
        source = {
            "output": "receipt-17",
            "value": correction.expected(first["inputs"], True),
        }
        cases = correction.replay_cases(source)
        self.assertEqual(len(cases), 5)
        self.assertTrue(all(len(row["checks"]) == 8 for row in cases))
        reused = cases[-1]
        actual = {item["pointer"][1:]: item["equals"] for item in reused["checks"]}
        self.assertFalse(actual["extra_check"] or actual["contact"])
        self.assertEqual(actual["reused"], "receipt-17")
        self.assertEqual(actual["decision"], "pending")
        self.assertEqual(actual["alternative"], "7")
        self.assertEqual(correction.RESULTS["visibility"]["enum"], ["project"])
        with self.assertRaises(AssertionError):
            correction.replay_expected(reused["inputs"], True)
        for name in ("check_key", "source_ref", "identifier"):
            with self.assertRaises(AssertionError):
                correction.replay_expected(
                    {"scenario": {**reused["inputs"]["scenario"], name: "foreign"}},
                    False,
                )

    def test_source_and_prior_are_distinct_and_keep_the_same_replay(self):
        old = correction.cases()[0]["inputs"]
        receipt = {"output": "test-receipt", "value": correction.expected(old, True)}
        original = correction.replay_cases(receipt)
        revised = correction.replay_cases(receipt, separate=True)
        self.assertEqual(original[-1], revised[-1])
        self.assertNotEqual(original[1]["inputs"], revised[1]["inputs"])
        retained = revised[3]
        self.assertEqual(retained["inputs"]["scenario"]["prior"], "NO_RECEIPT")
        values = {x["pointer"][1:]: x["equals"] for x in retained["checks"]}
        self.assertEqual(values["source_ref"], "record-B")
        self.assertEqual(values["decision"], "ordinary")
        self.assertFalse(values["extra_check"])
        rejected = {
            "outcome": "inconclusive",
            "feedback_output": {"id": "sample"},
            "policy": {"verification_cases": original},
        }
        row = {
            "phase": "verification",
            "case": "case-3",
            "value": {"source_ref": "record-B"},
        }
        with self.assertRaises(AssertionError):
            correction.source_feedback(rejected, [row])
        row["value"]["source_ref"] = "-"
        self.assertTrue(correction.source_feedback(rejected, [row]))

    def test_e2_verification_is_a_manual_decision(self):
        item = policy("baseline", "independent")
        self.assertFalse(item["skill"]["personal"]["auto_adopt"])
        self.assertNotEqual(item["proposer_ref"], item["evaluation"]["reviewer_ref"])
        samples = item["verification_cases"]
        self.assertEqual(len({x["key"] for x in samples}), 5)
        self.assertEqual(item["evaluation"]["repetitions"], 3)
        self.assertEqual(
            [x["class"] for x in samples],
            ["original", "holdout", "holdout", "retained", "retained"],
        )


if __name__ == "__main__":
    unittest.main()
