"""Exercise a nested real data question. Run on an isolated rsi_host with DSH and Codex.

Run 'start', then 'inspect'. Restart the Host while blocked, then run 'answer'
after reviewing the question and 'review' after checking the resulting title.
"""

import argparse
import json
import os
import sys
from pathlib import Path
from uuid import uuid4

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "entrypoints"))
from delegation_smoke import ENTRY, Invalid, build, install, project
from intake import ROOT, Client, access_payload, material, write

OUT = ROOT / "target/domain-onboarding/relay-live"


def read(name):
    return json.loads((OUT / (name + ".json")).read_text())


def save(name, value):
    write(OUT / (name + ".json"), value)


def start(c, *, editor=True):
    assert not (OUT / "case.json").exists()
    domains = ["print-source", "print-broker", "print-editor"]
    workspace = OUT / uuid4().hex
    workspace.mkdir()
    for index, name in enumerate(domains):
        binary = build(
            workspace,
            name,
            index < 2,
            budget=(2, 1, None)[index],
            agent=editor if index == 2 else False,
        )
        current = c.call("query.domain.active")
        if not any(name == row.get("domain_id") for row in current.get("domains", [])):
            install(c, name, binary)
    scopes = [project(c, name) for name in domains]
    for index in (1, 2):
        name = domains[index]
        entry = {
            "name": ENTRY,
            "type_ref": name + ".ticket:1",
            "workflow_ref": name + ".serve:1",
            "automatic": True,
            "result_ports": ["result"],
            "sources": [scopes[index - 1]["project_id"]],
        }
        if index == 2:
            entry["origin_field"] = "origin"
        c.call(
            "workflow.delegation.publish",
            **scopes[index],
            entry=entry,
            expected_revision=0,
            command_id=uuid4().hex,
        )
    owner = {
        "epoch": scopes[0]["domain_epoch"],
        "project_id": scopes[0]["project_id"],
        "entity_id": str(uuid4()),
    }
    data = {"materials": []}
    for dest in reversed(scopes[1:]):
        data = {"destination": dest["project_id"], "data": data}
    ticket = c.call(
        "domain.entity.put",
        **owner,
        type_ref="print-source.ticket:1",
        expected_revision=0,
        command_id=uuid4().hex,
        data=data,
    )
    root = c.call(
        "domain.workflow.start",
        **owner,
        expected_revision=ticket["revision"],
        command_id=uuid4().hex,
    )["execution_id"]
    save("case", {"root": root, "scopes": scopes, "editor": editor})


def main():
    os.umask(0o077)
    p = argparse.ArgumentParser()
    p.add_argument("action", choices=("start", "inspect", "answer", "review"))
    args = p.parse_args()
    url = read("ready")["url"]
    assert (
        __debug__
        and url.startswith("http://127.0.0.1:")
        and not OUT.stat().st_mode & 0o077
    )
    c = Client(url, access_payload(url)["access_token"])
    if args.action == "start":
        start(c)
    case = read("case")
    scope, broker, target = case["scopes"]
    root = case["root"]
    chain = []
    for i, current in enumerate(case["scopes"]):
        runtime = c.call(
            "query.domain.workflow",
            epoch=current["domain_epoch"],
            project_id=current["project_id"],
            execution_id=root,
        )["runtime"]
        save("view-" + str(i), runtime)
        step = runtime["steps"][0]
        print(i, root, runtime["status"], step["status"], step.get("reason", "")[:130])
        tickets = c.call("query.workflow_delegation", **current, root=root)["items"]
        if not tickets:
            break
        assert len(tickets) == 1 and i < 2
        record = tickets[0]
        chain.append(record)
        row = record["value"]
        print(row["status"], row.get("diagnostic"), row.get("question"))
        root = row.get("target_root")
        if not root:
            break
    save("chain", chain)
    if len(chain) != 2 or not root:
        assert args.action in ("inspect", "start")
        return
    out, downstream = chain
    outer, inner = out["value"], downstream["value"]
    assert inner["parent"] == outer["id"] and inner["chain"] == [
        scope["project_id"],
        broker["project_id"],
    ]
    if outer["status"] == "waiting_input":
        assert inner["status"] == "waiting_input"
        q = outer["question"]
        assert q["via"] == inner["id"] and q["downstream"] == inner["question"]["id"]
        if not (OUT / "blocked.json").exists():
            save(
                "blocked",
                {
                    "pid": read("ready")["pid"],
                    "question": q,
                    "root": root,
                    "chain": chain,
                },
            )
        if args.action == "answer":
            previous = read("blocked")
            assert (
                previous["pid"] != read("ready")["pid"]
                and q == previous["question"]
                and root == previous["root"]
            )
            title = "冬季校样 " + uuid4().hex[:8]
            doc = c.upload(scope, material("title.txt", title.encode()), "input")
            cmd = dict(
                **scope,
                delegation_id=outer["id"],
                expected_revision=out["revision"],
                command_id=uuid4().hex,
                question_id=q["id"],
                input="以本次补充的 txt 全文作付印标题，不加引号。",
                materials=[doc],
            )
            try:
                c.call(
                    "workflow.delegation.answer",
                    **{**cmd, "command_id": uuid4().hex, "question_id": "0" * 64},
                )
            except Invalid as error:
                print("rejected stale question", error)
            else:
                raise AssertionError("stale question accepted")
            response = c.call("workflow.delegation.answer", **cmd)
            assert c.call("workflow.delegation.answer", **cmd) == response
            save("answer", {"cmd": cmd, "title": title, "receipt": response})
            return
    if inner["status"] in ("reported", "accepted"):
        port = inner["report"]["outputs"]["result"]
        output = c.call(
            "workflow.outputs.read",
            **target,
            id=root,
            ids=[port["output_id"]],
            offset=0,
            max_bytes=65536,
        )["outputs"][0]["data"]
        save("output", output)
        print("title", output["value"], read("answer")["title"])
        assert output["value"] == {"title": read("answer")["title"]}
        assert inner["last_answer"]["origin"] == read("blocked")["question"]["id"]
        assert outer["target_root"] == inner["root"] and root == read("blocked")["root"]
        if args.action == "review":
            for current, rec in ((broker, downstream), (scope, out)):
                row = rec["value"]
                if row["status"] == "reported":
                    cmd = dict(
                        **current,
                        command_id=uuid4().hex,
                        delegation_id=row["id"],
                        expected_revision=rec["revision"],
                        report_digest=row["report_digest"],
                    )
                    ack = c.call("workflow.delegation.review", **cmd)
                    assert c.call("workflow.delegation.review", **cmd) == ack
                    save("review-" + row["id"], {"cmd": cmd, "receipt": ack})
                    return
    if outer["status"] == inner["status"] == "accepted" and all(
        read("view-" + str(i))["status"] == "completed" for i in range(3)
    ):
        save(
            "verified",
            {
                "roots": [case["root"], outer["target_root"], inner["target_root"]],
                "title": read("output")["value"]["title"],
                "question": read("blocked")["question"],
                "tickets": [outer["id"], inner["id"]],
            },
        )
    assert args.action in ("inspect", "start")


if __name__ == "__main__":
    main()
