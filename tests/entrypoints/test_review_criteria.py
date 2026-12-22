#!/usr/bin/env python3
"""The current review report states a verdict per criterion and stays readable by the gates
that take approve, summary and checks. .venv/bin/python tests/entrypoints/test_review_criteria.py"""
import json
import unittest
from pathlib import Path

import jsonschema

ROOT = Path(__file__).resolve().parents[2]
DELIVERIES = ROOT / "plugins/software-development/catalog/deliveries"


def schema():
    records = [json.loads(p.read_text()) for p in DELIVERIES.glob("builtin-delivery-review-v*.json")]
    return max(records, key=lambda r: r["revision"])["data"]["content_schema"]


def report(approve, *verdicts, **extra):
    return {"approve": approve, "summary": "结论", "checks": [{"key": "scope", "passed": approve, "evidence": "第 2 节"}],
            "criteria": [{"id": f"C{i}", "verdict": v, "evidence": "src/a.mjs:3"} for i, v in enumerate(verdicts)], **extra}


class ReviewCriteria(unittest.TestCase):
    def valid(self, value):
        return jsonschema.Draft202012Validator(schema()).is_valid(value)

    def test_every_round_states_verdicts(self):
        self.assertTrue(self.valid(report(True, "passed", "not_reviewed")))
        self.assertTrue(self.valid(report(False, "passed", "failed")))
        self.assertFalse(self.valid(report(True)))
        self.assertFalse(self.valid({k: v for k, v in report(True, "passed").items() if k != "criteria"}))
        self.assertFalse(self.valid(report(True, "ok")))
        self.assertFalse(self.valid(report(True, "passed", verdicts=[])))
        self.assertFalse(self.valid(report(True, "passed", criteria=[{"id": "C1", "verdict": "passed", "evidence": " "}])))

    def test_a_failed_criterion_cannot_be_approved(self):
        self.assertFalse(self.valid(report(True, "passed", "failed")))

    def test_the_replayed_reviews_lacked_verdicts(self):
        for path in sorted((ROOT / "tests/fixtures/replay/arch-utilities/software").glob("review-r?.json")):
            self.assertFalse(self.valid(json.loads(path.read_text())["value"]), path.name)


if __name__ == "__main__":
    unittest.main()
