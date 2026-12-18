"""Audit saved Feature and Task inputs, including upstream signed deliveries.

Does not start a Host, modify a running project, or consult any credentials.
The caller may save the emitted JSON in its own evidence directory.
"""

import argparse
import hashlib
import json
from pathlib import Path


def digest(value):
    body = json.dumps(value, sort_keys=True, ensure_ascii=False, separators=(",", ":"))
    return hashlib.sha256(body.encode()).hexdigest()


def trace(folder):
    assert __debug__
    tree = json.loads((folder / "tree.json").read_bytes())
    bindings = json.loads((folder / "agent-evidence.json").read_bytes())["actors"]
    (root,) = [
        key
        for key, v in tree.items()
        if v["runtime"]["workflow_ref"]
        == "software-development.workflow-feature-development:21"
    ]
    feature = tree[root]["runtime"]
    steps = {s["step"]: s for s in feature["steps"]}
    request = feature["inputs"]["feature"]
    assert request["materials"] and request["request_revision"] >= 1
    assert all(
        m["project_id"] == feature["project_id"]
        and not m["purpose"].startswith("holdout:")
        for m in request["materials"]
    )
    approved = {}
    for name in ("requirements", "design"):
        report = steps[name]["outputs"]["result"]
        review = steps[name + "_review"]
        for receipt in (folder / "approvals").glob("*-receipt.json"):
            response = json.loads(receipt.read_bytes())
            snapshot = json.loads(
                (receipt.parent / (response["snapshot"] + ".json")).read_bytes()
            )
            assert digest(snapshot) == response["snapshot"]
            args = snapshot["request"]["data"]["request"]["arguments"]
            if args["execution_id"] != review["id"]:
                continue
            assert snapshot["project"] == feature["project_id"]
            assert args["outputs"] == review["outputs"]
            result = response["result"]
            assert response["request"] == snapshot["request"]["id"] == result["id"]
            assert result["status"] == "approved" and result["decision_ref"]
            value = snapshot["outputs"][report]
            assert value["execution_id"] == steps[name]["id"]
            assert value["sha256"] == digest(value["value"])
            assert name not in approved
            approved[name] = {
                "output": report,
                "sha256": value["sha256"],
                "decision": result["decision_ref"],
            }
    assert set(approved) == {"requirements", "design"}
    dispatched = []
    for identity, view in tree.items():
        run = view["runtime"]
        assert run["inputs"]["feature"] == request
        assert run["project_id"] == feature["project_id"]
        if identity != root:
            assert (
                run["workflow_ref"]
                == "software-development.workflow-task-development:17"
            )
        required = (
            {
                "requirements": [],
                "design": ["requirements"],
                "planning": ["requirements", "design"],
                "product_acceptance": ["requirements"],
            }
            if identity == root
            else {"tests": ["requirements", "design"], "implementation": ["design"]}
        )
        for op, upstream in required.items():
            (step,) = [s for s in run["steps"] if s["step"] == op]
            assert step["status"] == "completed" and step["turn_id"]
            (matching,) = [row for row in bindings if row["turn"] == step["turn_id"]]
            assert (
                matching["session"] == step["session_id"]
                and matching["agent"] == step["agent_revision_id"]
                and matching["operation"] == op
            )
            assert step["inputs"]["feature"] == request
            for name in upstream:
                assert digest(step["inputs"][name]) == approved[name]["sha256"]
            dispatched.append(
                {
                    "instance": identity,
                    "operation": op,
                    "turn": step["turn_id"],
                    "input_digest": step["input_digest"],
                    "approved_sources": upstream,
                }
            )
    assert len(tree) > 1
    return {
        "root": root,
        "feature_digest": digest(request),
        "material_sha256": [m["sha256"] for m in request["materials"]],
        "approved": approved,
        "dispatches": dispatched,
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path)
    print(json.dumps(trace(parser.parse_args().folder), ensure_ascii=False, indent=2))
