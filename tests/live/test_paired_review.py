"""P5 evidence must keep the paired trials and the actual independent reviewer."""

import unittest

from paired_review import verify_review
from p5a_improvement import verification
from p5b_skill_improvement import verification as skill_verification


def evidence():
    probe = {"cached": "outdated", "current": "commit", "authoritative": "commit", "mode": "report"}
    cases = verification(probe, "commit", "cached")
    return {
        "candidate_digest": "digest",
        "policy": {"verification_cases": cases, "evaluation": {"reviewer_ref": "reviewer:1"}},
        "evaluation_report": {"decision": "eligible"},
        "proposal_output": {
            "model_identity": {"provider": "openai", "family": "openai"},
            "session_id": "proposal", "turn_id": "p1",
        },
        "independent_review": {
            "receipt": {"request_id": "request", "approve": True, "candidate_digest": "digest"},
            "output": {
                "agent_revision_id": "reviewer:1", "read_only": True,
                "model_identity": {"provider": "zai-coding-cn", "family": "zai", "model": "glm-5.3-flash"},
                "session_id": "independent", "turn_id": "r1",
            },
        },
        **{side: [
            {"run_id": f"{side}-{case['key']}-{repeat}", "case": case["key"],
             "passed": side == "verification" or case["baseline_passes"]}
            for case in cases for repeat in range(3)
        ] for side in ("verification", "baseline_verification")},
    }


class PairedReviewTests(unittest.TestCase):
    def test_complete_trial_and_disjoint_skill_holdouts(self):
        verify_review(evidence(), "request")
        seen = set()
        for updated in [False, True]:
            cases = skill_verification("commit", updated)
            self.assertEqual([c["class"] for c in cases],
                             ["original", "holdout", "holdout", "retained", "retained"])
            for case in cases:
                name = case["inputs"]["probe"]["case"]
                if case["class"] == "holdout":
                    self.assertNotIn(name, seen)
                seen.add(name)

    def test_no_reused_or_missing_trial_and_no_undetected_regression(self):
        for field, bad in [("run_id", ""), ("run_id", "baseline_verification-original-0"), ("case", "another"), ("passed", False)]:
            with self.subTest(field=field):
                data = evidence()
                data["verification"][0][field] = bad
                with self.assertRaises(AssertionError):
                    verify_review(data, "request")

    def test_reviewer_cannot_be_substituted_or_review_a_different_candidate(self):
        for field, bad in [("read_only", False), ("session_id", "proposal"), ("turn_id", "p1"),
                           ("agent_revision_id", "reviewer:2")]:
            with self.subTest(field=field):
                data = evidence()
                data["independent_review"]["output"][field] = bad
                with self.assertRaises(AssertionError):
                    verify_review(data, "request")
        data = evidence()
        with self.assertRaises(AssertionError):
            verify_review(data, "different")
        data["candidate_digest"] = "different"
        with self.assertRaises(AssertionError):
            verify_review(data, "request")
