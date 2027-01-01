#!/usr/bin/env python3
"""The current review report states a verdict per criterion, says which kinds of input it tried
on each, and stays readable by the gates that take approve, summary and checks.
.venv/bin/python tests/entrypoints/test_review_criteria.py"""
import json
import unittest
from pathlib import Path

import jsonschema

ROOT = Path(__file__).resolve().parents[2]
DELIVERIES = ROOT / "plugins/software-development/catalog/deliveries"
KINDS = ("normal", "missing", "wrong_type", "duplicate", "wrong_reference", "extra_field", "item_isolation")


def schema():
    records = [json.loads(p.read_text()) for p in DELIVERIES.glob("builtin-delivery-review-v*.json")]
    return max(records, key=lambda r: r["revision"])["data"]["content_schema"]


def row(number, verdict):
    judged = {"cells": {kind: {"status": "checked", "evidence": "代入的输入与结果"} for kind in KINDS}}
    return {"id": f"C{number}", "verdict": verdict, "evidence": "src/a.mjs:3", **(judged if verdict != "not_reviewed" else {})}


def report(approve, *verdicts, **extra):
    return {"approve": approve, "summary": "结论", "checks": [{"key": "scope", "passed": approve, "evidence": "第 2 节"}],
            "criteria": [row(i, v) for i, v in enumerate(verdicts)], "tests_need_change": False, **extra}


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
        self.assertFalse(self.valid(report(True, criteria=[{**row(1, "passed"), "evidence": " "}])))

    def test_a_judged_criterion_says_what_it_tried_for_every_kind_of_input(self):
        def judged(cells, verdict="passed"):
            return self.valid(report(verdict == "passed", criteria=[{**row(1, verdict), "cells": cells}]))
        cells = row(1, "passed")["cells"]
        self.assertFalse(self.valid(report(True, criteria=[{"id": "C1", "verdict": "passed", "evidence": "看过"}])))
        for kind in KINDS:
            self.assertFalse(judged({k: v for k, v in cells.items() if k != kind}), kind)
            self.assertFalse(judged({**cells, kind: {"status": "checked", "evidence": " "}}), kind)
            self.assertFalse(judged({**cells, kind: {"status": "defect", "evidence": "位置与结果"}}), kind)
            self.assertTrue(judged({**cells, kind: {"status": "defect", "evidence": "位置与结果"}}, "failed"), kind)
        self.assertFalse(judged({**cells, "another": cells["normal"]}))

    def test_every_report_says_whether_the_tests_have_to_change(self):
        self.assertFalse(self.valid({k: v for k, v in report(False, "failed").items() if k != "tests_need_change"}))
        self.assertTrue(self.valid(report(False, "failed", tests_need_change=True)))

    def test_a_failed_criterion_cannot_be_approved(self):
        self.assertFalse(self.valid(report(True, "passed", "failed")))

    def test_the_replayed_reviews_lacked_verdicts(self):
        for path in sorted((ROOT / "tests/fixtures/replay/arch-utilities/software").glob("review-r?.json")):
            self.assertFalse(self.valid(json.loads(path.read_text())["value"]), path.name)


if __name__ == "__main__":
    unittest.main()
