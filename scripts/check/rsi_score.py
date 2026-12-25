#!/usr/bin/env python3
"""Score the findings of the improvement observer against the question bank.

A replay of a reconstructed sample names its question (`question`). A finding of real data is
matched by the place and the error form the bank gives. A question counts as found only when a
finding with the expected signal is matched to it. Findings that match no question are listed
as `other`; whether one is a false alarm is a person's judgement, so they are never hidden.
"""
import argparse
import json
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
BANK = ROOT / "tests/rsi/bank.json"
UNRAISED = {"ignored", "counting"}


def question_of(finding: dict, questions: list[dict]) -> str | None:
    if finding.get("question"):
        return finding["question"]
    for question in questions:
        match = question.get("match")
        if (
            match
            and finding["signal"] == question["signal"]
            and finding["place"] == match["place"]
            and re.search(match["form"], finding["form"])
        ):
            return question["id"]
    return None


def score(questions: list[dict], findings: list[dict], split: str) -> dict:
    asked = [q for q in questions if q["expected"] and split in ("all", q["split"])]
    owners = [(question_of(f, questions), f) for f in findings]
    matched = {
        q["id"]: [f for owner, f in owners if owner == q["id"] and f["signal"] == q["signal"]]
        for q in asked
    }
    found = [q for q in asked if matched[q["id"]]]
    judged = [q for q in found if any(f.get("category") for f in matched[q["id"]])]
    # A question can have several findings. "unknown" is an honest answer, not a wrong one.
    answers = {q["id"]: {f["category"] for f in matched[q["id"]] if f.get("category")} for q in judged}
    right = [q for q in judged if q["category"] in answers[q["id"]] <= {q["category"], "unknown"}]
    undecided = [q for q in judged if answers[q["id"]] == {"unknown"}]
    return {
        "split": split,
        "asked": len(asked),
        "found": len(found),
        "missed": [q["id"] for q in asked if not matched[q["id"]]],
        "raised_but_count_only": [
            q["id"] for q in asked
            if q.get("count_only") and any(f["status"] not in UNRAISED for f in matched[q["id"]])
        ],
        "judged": len(judged),
        "category_right": len(right),
        "undecided": [q["id"] for q in undecided],
        "category_wrong": {
            q["id"]: sorted(answers[q["id"]])
            for q in judged if q not in right and q not in undecided
        },
        "other": [
            {key: f.get(key) for key in ("signal", "place", "form", "count", "category")}
            for owner, f in owners if owner is None and f["status"] not in UNRAISED
        ],
    }


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("findings", type=Path, nargs="+", help="JSON arrays written by a replay")
    parser.add_argument("--bank", type=Path, default=BANK)
    parser.add_argument("--split", choices=("open", "held", "all"), default="open")
    args = parser.parse_args()
    questions = json.loads(args.bank.read_text())["questions"]
    findings = [row for path in args.findings for row in json.loads(path.read_text())]
    print(json.dumps(score(questions, findings, args.split), ensure_ascii=False, indent=2))


if __name__ == "__main__":
    main()
