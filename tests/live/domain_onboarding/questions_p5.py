"""P5 nested two-fact request, using a private rsi_host and released SDK.

The driver can pause a single source, reply to a specific observed question,
and review one observed report. It cannot dispatch the editor or run its tools.
"""

import argparse
import json
import os
import re
import sys
from importlib import import_module
from pathlib import Path
from uuid import uuid4

ROOT = Path(__file__).resolve().parents[3]


def connect(folder, sdk):
    host = folder.resolve()
    assert __debug__ and host.is_relative_to(ROOT / "target/domain-onboarding")
    assert (
        host != ROOT / "target/domain-onboarding" and host.stat().st_mode & 0o077 == 0
    )
    ready = json.loads((host / "ready.json").read_text())
    assert re.fullmatch(r"http://127\.0\.0\.1:[1-9]\d*", ready["url"])
    sys.path.insert(0, str(sdk.resolve() / "lib/materials"))
    trial = import_module("trial")
    questions = import_module("questions")
    delegation_smoke = import_module("delegation_smoke")

    assert Path(trial.__file__).resolve().is_relative_to(sdk.resolve())
    delegation_smoke.SDK = sdk.resolve()
    questions.OUT = host / "proof"
    questions.OUT.mkdir(mode=0o700, exist_ok=True)
    url = ready["url"]
    client = trial.Client(
        url, questions.access_payload(url)["access_token"], timeout=80
    )
    assert client.call("query.workspace")["data_root"] == str(host / "data/core")
    return client, questions, ready


def view(c, scope, root):
    return c.call(
        "query.domain.workflow",
        epoch=scope["domain_epoch"],
        project_id=scope["project_id"],
        execution_id=root,
    )


def state(c, case):
    roots, tickets, views = [case["root"]], [], []
    for i, scope in enumerate(case["scopes"]):
        root = roots[-1]
        state = view(c, scope, root)
        views.append(state)
        run = state["runtime"]
        step = run["steps"][0]
        print(i, root, run["status"], step["status"], run.get("paused"))
        rows = c.call("query.workflow_delegation", **scope, root=root)["items"]
        if not rows:
            break
        (ticket,) = rows
        row = ticket["value"]
        tickets.append(ticket)
        assert row["root"] == root and row["source"] == scope["project_id"]
        assert row["chain"] == [s["project_id"] for s in case["scopes"][: i + 1]]
        if i:
            assert row["parent"] == tickets[0]["value"]["id"]
        print("ticket", row["status"], row.get("diagnostic"), row.get("question"))
        if not row.get("target_root"):
            break
        roots.append(row["target_root"])
    return {"roots": roots, "tickets": tickets, "views": views}


def change_pause(c, case, current, pause):
    original = current["views"][0]
    run = original["runtime"]
    assert run["paused"] is not pause
    receipt = c.call(
        "workflow.pause" if pause else "workflow.resume",
        **case["scopes"][0],
        target=case["root"],
        command_id=uuid4().hex,
        expected_revision=original["record"]["revision"],
        payload={
            "control_version": run["control_version"],
            "plan_revision_id": run["active_plan_revision_id"],
            "reason": "三方校样委托，暂停期间只收件",
        },
    )
    assert receipt["accepted"]
    assert view(c, case["scopes"][0], case["root"])["runtime"]["paused"] is pause
    return receipt


def exercise(c, api, ready, case, current, args):
    if len(current["roots"]) != 3:
        assert args.action == "inspect"
        return
    outer, inner = [t["value"] for t in current["tickets"]]
    status = outer["status"]
    waiting = status == "waiting_input"
    if waiting:
        assert inner["status"] == "waiting_input"
        q = outer["question"]
        assert q["via"] == inner["id"] and q["downstream"] == inner["question"]["id"]
        assert current["views"][2]["runtime"]["steps"][0]["status"] == "waiting_input"
        for v in current["views"]:
            assert v["runtime"]["status"] != "completed"
        tag = "second" if outer.get("last_answer") else "first"
        if not (api.OUT / (tag + ".json")).exists():
            api.save(tag, {**current, "pid": ready["pid"]})
        if args.action == "inspect":
            target = case["scopes"][2]
            usage = c.call(
                "query.sessions",
                **target,
                view="usage",
                root_instance_id=current["roots"][2],
                limit=100,
            )
            assert not usage["next_cursor"]
            turns = usage["turns"]
            controls = []
            for session in sorted({t["session_id"] for t in turns}):
                controls.extend(
                    {
                        "operation": w["operation_id"],
                        "status": w["status"],
                        "revoked": w["writer_revoked"],
                    }
                    for w in c.call("query.session", **target, id=session)["executions"]
                )
            idle = (
                bool(turns)
                and all(t["status"] == "completed" for t in turns)
                and all(w["revoked"] and w["status"] == "released" for w in controls)
            )
            print("all observed turns and workers settled", idle)
            api.save(
                tag + "-activity",
                {
                    "settled": idle,
                    "workers": controls,
                    "turns": [
                        {
                            k: t[k]
                            for k in ("session_id", "turn_id", "role_ref", "status")
                        }
                        for t in turns
                    ],
                },
            )
        if args.action != "inspect":
            assert args.question == q["id"], "Specify the exact pending question"
    if args.action == "inspect" and inner["status"] not in ("reported", "accepted"):
        return
    first = api.read("first")
    assert first["roots"] == current["roots"]
    assert all(
        old["value"]["id"] == new["value"]["id"]
        for old, new in zip(first["tickets"], current["tickets"], strict=True)
    )
    if args.action == "pause":
        assert waiting and tag == "first" and ready["pid"] != first["pid"]
        assert q == first["tickets"][0]["value"]["question"]
        api.save("reopened", {**current, "pid": ready["pid"]})
        api.save("paused", change_pause(c, case, current, True))
    elif args.action in ("partial", "image"):
        assert waiting
        from questions_answers import reply

        reply(c, api, case, current, args.action == "partial", tag)
    elif args.action == "resume":
        assert status == "answer_pending" and inner["status"] == "waiting_input"
        assert outer["answer"]["question_id"] == args.question
        assert outer["answer"]["materials"] == api.read("partial")["cmd"]["materials"]
        original = first["tickets"][1]["value"]["question"]
        # A controller can record its pending decision while this question
        # is in the inbox. Match the immutable question, not control counters.
        for key in ("id", "text", "turn_id", "instance"):
            assert inner["question"][key] == original[key]
        for key in ("execution_id", "step", "plan_revision_id"):
            assert inner["question"]["binding"][key] == original["binding"][key]
        before = first["views"][2]["runtime"]["steps"][0]
        after = current["views"][2]["runtime"]["steps"][0]
        for key in ("status", "id", "turn_id", "session_id", "outputs"):
            assert after[key] == before[key], key
        api.save("paused-inbox", current)
        api.save("resumed", change_pause(c, case, current, False))
    elif args.action in ("review", "inspect"):
        from questions_answers import review

        review(c, api, case, current, args.action == "review")


def main():
    os.umask(0o077)
    parser = argparse.ArgumentParser()
    parser.add_argument(
        "action",
        choices=[
            "start",
            "start-handoff",
            "inspect",
            "pause",
            "partial",
            "resume",
            "image",
            "review",
            "check-stop",
        ],
    )
    parser.add_argument("--host", type=Path, required=True)
    parser.add_argument("--sdk", type=Path, required=True)
    parser.add_argument("--question")
    args = parser.parse_args()
    c, api, ready = connect(args.host, args.sdk)
    starting = args.action in ("start", "start-handoff")
    if starting:
        api.start(c, editor="proof" if args.action == "start" else True)
    case = api.read("case")
    assert case["editor"] == "proof" or (
        case["editor"] is True and args.action in ("start-handoff", "inspect", "review")
    )
    current = state(c, case)
    api.save("last", current)
    if args.action == "check-stop":
        unresolved = api.read("unresolved")
        (prior,) = unresolved["executions"]
        assert prior["status"] == "prepared" and not prior["writer_revoked"]
        session = c.call("query.session", **case["scopes"][2], id=unresolved["session"])
        (worker,) = [w for w in session["executions"] if w["id"] == prior["id"]]
        assert all(
            worker[k] == prior[k]
            for k in ("session_id", "operation_id", "image_digest")
        )
        assert worker["writer_revoked"] and worker["status"] == "released"
        (turn,) = [
            t for t in session["turns"] if t["id"] == unresolved["turns"][0]["id"]
        ]
        assert not turn["consumed"]
        api.save(
            "retired",
            {
                "worker": {k: worker[k] for k in prior},
                "turn": {k: turn[k] for k in ("id", "status", "consumed")},
                "host": ready["host_sha256"],
            },
        )
        print(
            "Released original worker without resending unconsumed turn",
            worker["operation_id"],
        )
        return
    if starting:
        return
    exercise(c, api, ready, case, current, args)


if __name__ == "__main__":
    main()
