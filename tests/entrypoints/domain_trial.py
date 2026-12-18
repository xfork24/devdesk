"""Exercise a non-file delivery against an isolated, installed Host."""

import argparse
import os
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(
    0, str(Path(os.environ.get("DEVDESK_SDK", ROOT / "sdk/domain")) / "lib/materials")
)
from domain_trial import run
from inputs import Invalid


def contract():
    return {
        "input_type": "incoming-register.letter:1",
        "output_type": "incoming-register.receipt:1",
        "workflow_ref": "incoming-register.register:1",
        "result_fields": ["category", "title"],
        "cases": [
            {
                "kind": kind,
                "input": {"title": title, "category": category, "confirmed": accepted},
                "reason": "" if accepted else "未满足 confirmed",
                "expected": {"title": title, "category": category} if accepted else {},
            }
            for kind, title, category, accepted in [
                ("positive", "来件一", "申请", True),
                ("negative", "未确认", "其他", False),
                ("holdout", "来件二", "答复", True),
            ]
        ],
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--host", type=Path, required=True)
    parser.add_argument("--archive", type=Path, required=True)
    args = parser.parse_args()
    request = {
        "host": args.host.resolve(),
        "archive": args.archive.resolve(),
        "domain": "incoming-register",
        "verification": contract(),
    }
    try:
        result = run(request)
        assert result["trial"]["passed"]
        assert len({s["execution_id"] for s in result["trial"]["cases"]}) == 3
        print("PASS", result["trial"])
    except Invalid as exc:
        print(exc.details)
        raise
    request["verification"]["cases"][0]["expected"]["category"] = "不匹配"
    try:
        run(request)
    except Invalid as exc:
        assert "独立预期" in str(exc), exc.details
    else:
        raise AssertionError("mismatched candidate accepted")
    print("PASS independent mismatch rejected")
