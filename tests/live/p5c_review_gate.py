#!/usr/bin/env python3
"""Read and sign a single exact engineering gate under delegated human authority."""
import argparse
import json
from pathlib import Path

from p5a_repository_delivery import save
from p5c_platform_improvement import connection
from workflow_observer import check_human_request, read_workflow_tree


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--request")
    parser.add_argument("--reason")
    parser.add_argument("--reject", action="store_true")
    args = parser.parse_args()
    context, client = connection(args.output)
    improvement = client.rpc("query.workflow_improvement", {"id": context["request_id"]})
    root = improvement["data"]["delivery_execution_id"]
    tree = read_workflow_tree(client, root, representation="detail")
    manager = client.rpc("query.orchestration", {"root_instance_id": root})
    decisions = [row for row in manager["decisions"] if row["data"]["status"] == "pending"]
    for identity in tree:
        control = client.rpc("query.workflow_control", {"id": identity, "view": "summary", "limit": 64})
        for gate in control.get("human_gates", {}).get("items", []):
            if gate["human_satisfied"] or any(row["id"] == gate["execution_id"] for row in decisions):
                continue
            decisions.append({
                "id": gate["execution_id"], "revision": gate["arguments"]["expected_step_revision"],
                "definition_id": identity, "approval_source": "workflow_step", "current": True,
                "data": {"status": "pending", "plan_revision_id": gate["plan_revision_id"],
                         "request": {key: gate[key] for key in ("operation", "arguments", "interaction")}},
            })
    if not args.request:
        print(json.dumps([{"id": row["id"], "instance": row["definition_id"],
                           "step": row["data"]["request"]["arguments"]["step"],
                           "source": row.get("approval_source")}
                          for row in decisions], ensure_ascii=False))
        return
    decision = next(row for row in decisions if row["id"] == args.request)
    check_human_request(client, tree, decision)
    materials = args.output / "gates" / args.request
    materials.mkdir(parents=True, exist_ok=True)
    request = decision["data"]["request"]
    for reference in request["interaction"]["materials"] + request["interaction"]["evidence"]:
        if identifier := reference.get("output_id"):
            observed = client.rpc("workflow.outputs.read", {"id": reference["instance_id"],
                                                             "ids": [identifier], "max_bytes": 65536})["outputs"][0]
            assert observed["id"] == identifier and "value" in observed["data"], identifier
            save(materials / (identifier + ".json"), observed)
    save(materials / "request.json", decision)
    if args.reason:
        if decision.get("approval_source") == "workflow_step":
            identity = decision["definition_id"]
            arguments = dict(request["arguments"])
            expected = arguments.pop("expected_revision")
            arguments.pop("instance_id")
            receipt = client.command("workflow.step.confirm", identity, expected,
                                     {**arguments, "accept_result": not args.reject, "reason": args.reason})
        else:
            receipt = client.command("workflow.decision.resolve", decision["id"], decision["revision"],
                                     {"approved": not args.reject, "reason": args.reason})
        save(materials / "decision.json", receipt)
    print(materials)


if __name__ == "__main__":
    main()
