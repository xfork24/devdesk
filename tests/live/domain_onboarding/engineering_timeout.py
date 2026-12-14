"""Preview or apply a single duration change in an isolated legacy Feature."""

import argparse
import copy
import os
import time

from engineering_approval import context
from engineering_trial import load, write


def run(expected):
    out, client, tree, pending = context()
    assert __debug__ and not pending and len(tree) == 3
    root = next(iter(tree))
    view = tree[root]
    runtime = view["runtime"]
    step = next(s for s in runtime["steps"] if s["step"] == "product_acceptance")
    assert step["status"] in ("cancelled", "failed") and not step["outputs"]
    assert step["failure"]["effect"] == "not_applied"
    assert step["failure"]["kind"] == "technical"
    session = client.rpc("query.session", {"id": step["session_id"], "limit": 3})
    assert session["turns"][0]["id"] == step["turn_id"]
    assert session["turns"][0]["status"] in ("cancelled", "failed")
    assert session["executions"][0]["writer_revoked"] is True
    before = runtime["plan"]["document"]
    prior = next(s for s in before["steps"] if s["key"] == step["step"])
    assert prior["budget"]["timeout_seconds"] == 300
    changed = copy.deepcopy(prior)
    changed["budget"]["timeout_seconds"] = 1800
    patch = {
        "plan_revision_id": runtime["active_plan_revision_id"],
        "reason": "受托隔离工程试验中，300 秒不足以完成两个 Task 的产品验收。仅将验收时限延长至 1800 秒，保持全部验收规则、角色、审批和候选不变。",
        "operations": [{"type": "upsert_step", "step": changed}],
    }
    plan = client.rpc("workflow.change.preview", {"id": root, "changeset": patch})
    bound = {
        "root": root,
        "execution": step["id"],
        "failure": step["failure"],
        "changeset": patch,
        "preview": plan,
    }
    token = plan["preview_hash"]
    print("Preview", token, sorted(plan["affected"]), flush=True)
    assert set(plan["affected"]) == {"approval", "merge", "product_acceptance"}
    assert all(
        not plan.get(field)
        for field in (
            "must_stop",
            "waivers",
            "bypassed",
            "budget_updates",
            "aggregation_updates",
        )
    )
    after = copy.deepcopy(plan["document"])
    amended = next(s for s in after["steps"] if s["key"] == step["step"])
    assert amended == changed
    amended["budget"]["timeout_seconds"] = 300
    assert before == after
    preview = out / "pm-timeout-preview.json"
    if expected is None:
        write(preview, bound)
        print("Only the stopped Agent timeout changes. No amendment submitted.")
        return
    assert token == expected and load(preview) == bound
    payload = {
        "plan_revision_id": patch["plan_revision_id"],
        "control_version": runtime["control_version"],
        "changeset": patch,
        "preview_hash": token,
    }
    receipt = client.command(
        "workflow.change.apply",
        root,
        view["record"]["revision"],
        payload,
        command_id="extend-only-" + token,
    )
    write(out / "pm-timeout-change.json", {"request": payload, "result": receipt})
    verify(out, client, root, runtime, plan)


def verify(out, client, root, runtime, plan):
    # The command durably accepts a prepared amendment. Wait for its commit.
    until = time.monotonic() + 120
    while True:
        updated = client.rpc("query.workflow_instance", {"id": root})["runtime"]
        if updated["active_plan_revision_id"] != runtime["active_plan_revision_id"]:
            break
        if time.monotonic() >= until:
            raise TimeoutError(
                "Existing amendment did not settle. Inspect before any retry."
            )
        time.sleep(2)
    assert updated["plan"]["document"] == plan["document"]
    assert updated["plan"]["standard_ref"] == runtime["plan"]["standard_ref"]
    retained = {
        s["id"]: s["outputs"]
        for s in runtime["steps"]
        if s["step"] not in plan["affected"]
    }
    assert retained and retained == {
        s["id"]: s["outputs"]
        for s in updated["steps"]
        if s["step"] not in plan["affected"]
    }
    write(
        out / "pm-timeout-verified.json",
        {
            "root": root,
            "preview_hash": plan["preview_hash"],
            "before": runtime["active_plan_revision_id"],
            "after": updated["active_plan_revision_id"],
            "retained": retained,
            "standard": runtime["plan"]["standard_ref"],
        },
    )
    print(
        "Applied", plan["preview_hash"], "retained", len(retained), "prior executions"
    )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--apply-preview")
    os.umask(0o077)
    if not __debug__:
        raise RuntimeError("Duration review requires Python assertions")
    run(parser.parse_args().apply_preview)
