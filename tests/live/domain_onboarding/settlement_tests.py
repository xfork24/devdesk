"""Offline checks for exact candidate approval in the local engineering probe."""

import json
import tempfile
import unittest
from pathlib import Path

from engineering_approval import reviewed_risks


class ApprovalRiskTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.file = Path(tmp.name) / "choices.json"
        self.sha = "a" * 40
        self.opinion = {"recommendation": "ready", "open_issues": []}
        packet = {
            "publication": {"revision": self.sha},
            "product_acceptance": self.opinion,
        }
        self.evidence = {
            "prd": {"value": "example"},
            "approval": {"value": {"inputs": packet}},
        }

    def test_candidate_and_recommendation_are_checked_even_without_risks(self):
        self.assertEqual(reviewed_risks(self.evidence, None, self.sha), [])
        with self.assertRaises(ValueError):
            reviewed_risks(self.evidence, None, "b" * 40)
        self.opinion["recommendation"] = "hold"
        with self.assertRaises(ValueError):
            reviewed_risks(self.evidence, None, self.sha)

    def test_decisions_cannot_be_reused_for_other_issues_or_candidates(self):
        issues = ["first", "second"]
        self.opinion.update(recommendation="needs_attention", open_issues=issues)
        reviewed = [
            {
                "candidate": self.sha,
                "issue": issue,
                "decision": "accept_risk",
                "reason": f"Isolated fixture only, no live release of {issue}",
            }
            for issue in issues
        ]
        with self.assertRaises(ValueError):
            reviewed_risks(self.evidence, None, self.sha)
        for items in (
            reviewed[:1],
            reviewed[::-1],
            [{**row, "candidate": "b" * 40} for row in reviewed],
            [{**row, "reason": ""} for row in reviewed],
        ):
            self.file.write_text(json.dumps(items))
            with self.assertRaises(ValueError):
                reviewed_risks(self.evidence, self.file, self.sha)
        self.file.write_text(json.dumps(reviewed))
        self.assertEqual(reviewed_risks(self.evidence, self.file, self.sha), reviewed)

    def test_ambiguous_packet_is_rejected(self):
        self.evidence["another"] = self.evidence["approval"]
        with self.assertRaises(ValueError):
            reviewed_risks(self.evidence, None, self.sha)


if __name__ == "__main__":
    unittest.main()
