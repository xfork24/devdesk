"""Two business replies and independent review for the live print-editor case."""

from uuid import uuid4

ANSWER = "workflow.delegation.answer"


def rejected(c, cmd, reason):
    from trial import Invalid

    try:
        c.call(ANSWER, **cmd)
    except Invalid as error:
        assert reason in str(error), error
        return error.details
    raise AssertionError("unexpected answer accepted")


def reply(c, api, case, current, partial, tag):
    scope, _, target = case["scopes"]
    ticket, downstream = current["tickets"]
    outer, inner = ticket["value"], downstream["value"]
    assert current["views"][0]["runtime"]["paused"] is partial
    assert partial == (tag == "first")
    if partial:
        name = "title.txt"
        title = "冬季校样 " + uuid4().hex[:8]
        data = title.encode()
        text = (
            "本次只确认付印标题，以附件 TXT 的原文为准。校样截图还需业务方核对再补交。"
        )
    else:
        prior = api.read("partial")
        title = prior["title"]
        assert outer["last_answer"]["question_id"] == prior["cmd"]["question_id"]
        assert inner["last_answer"]["origin"] == prior["cmd"]["question_id"]
        assert prior["cmd"]["question_id"] != outer["question"]["id"]
        name = "proof.png"
        data = (
            api.ROOT / "target/domain-onboarding/samples/public/口径示例.png"
        ).read_bytes()
        text = (
            "已审核校样图，按 PNG 末行等号后的数值原样付印。标题沿用上次已提交的 TXT。"
        )
    doc = c.upload(scope, api.material(name, data), "input")
    cmd = {
        **scope,
        "delegation_id": outer["id"],
        "expected_revision": ticket["revision"],
        "question_id": outer["question"]["id"],
        "command_id": uuid4().hex,
        "intent": "supplement",
        "input": text,
        "materials": [doc],
    }
    old_id = "0" * 64 if partial else prior["cmd"]["question_id"]
    failures = {
        "stale": rejected(
            c, {**cmd, "command_id": uuid4().hex, "question_id": old_id}, "问题已变化"
        ),
    }
    if partial:
        foreign = c.upload(target, api.material("elsewhere.txt", b"Unrelated"), "input")
        failures["other_project"] = rejected(
            c,
            {**cmd, "materials": [foreign], "command_id": uuid4().hex},
            "补件不得跨项目",
        )
    api.save("intent-" + tag, cmd)
    result = c.call(ANSWER, **cmd)
    assert result["value"]["status"] == "answer_pending"
    replay = c.call(ANSWER, **cmd)
    assert replay["value"]["operator_command"] == result["value"]["operator_command"]
    if partial:
        assert replay == result
        failures["mutation"] = rejected(c, {**cmd, "input": "替换此前回复"}, "同一命令")
    api.save(
        "partial" if partial else "image",
        {
            "cmd": cmd,
            "title": title,
            "receipt": result,
            "replay": replay,
            "rejected": failures,
        },
    )
    print(tag, name, result["value"]["status"], "rejected", sorted(failures))


def review(c, api, case, current, approve):
    outer, inner = [ticket["value"] for ticket in current["tickets"]]
    scope, broker, target = case["scopes"]
    assert inner["status"] in ("reported", "accepted")
    root = current["roots"][-1]
    step = current["views"][2]["runtime"]["steps"][0]
    result = inner["report"]["outputs"]["result"]
    output = c.call(
        "workflow.outputs.read",
        **target,
        id=root,
        ids=[result["output_id"]],
        offset=0,
        max_bytes=65536,
    )["outputs"][0]["data"]
    handoff = case["editor"] is True
    expected = {"title": api.read("partial")["title"]}
    if not handoff:
        expected["figure"] = "2.50"
    assert output["value"] == expected
    reply = api.read("partial" if handoff else "image")
    assert inner["last_answer"]["origin"] == reply["cmd"]["question_id"]
    assert outer["last_answer"]["question_id"] == inner["last_answer"]["origin"]
    if handoff:
        assert outer["last_answer"]["subject"] == "proof-replacement"
        assert outer["last_answer"] == reply["receipt"]["value"]["answer"]
        assert inner["last_answer"]["subject"] == "proof-replacement"
        assert (
            reply["cmd"]["question_id"]
            == api.read("first")["tickets"][0]["value"]["question"]["id"]
        )
        closed, lost = api.read("closed"), api.read("lost-access")
        assert closed["closed"] and closed["subject"] == "proof-origin"
        assert closed["question"] == lost["question"] == reply["cmd"]["question_id"]
        assert closed["pid"] == api.read("first")["pid"] != lost["pid"]
        assert closed["at"] <= lost["at"] <= reply["at"]
        assert lost["login"] == lost["answer"] == 401
    for ticket in [outer, inner]:
        assert sum(e["status"] == "answer_pending" for e in ticket["events"]) == len(
            expected
        )
    assert step["status"] == "completed"
    session = step["session_id"]
    page = c.call("query.session", **target, id=session, limit=100)
    agent = page["session"]["runtime_binding"]["agent_configuration"]
    assert agent["model_revision_id"] == "builtin-model-glm-5-3-flash:1"
    assert agent["harness_revision_id"] == "builtin-harness-dsh-multi-provider:3"
    records = c.call(
        "query.tool_calls",
        **target,
        session_id=session,
        tool_ref="builtin-tool-material-process:1",
        limit=100,
    )["records"]
    found = {}
    for row in records:
        data = row["data"]
        if row["type"] != "platform_call" or data["status"] != "succeeded":
            continue
        req = data["request"]
        assert req["project_id"] == target["project_id"] and req["instance_id"] == root
        assert req["caller"]["session_id"] == session
        assert req["caller"]["execution_id"] == step["id"]
        if req["arguments"]["operation"] != "inspect":
            continue
        assert data["receipt"]["success"] is True
        assert data["receipt"]["structured_content"] == data["platform_receipt"]
        for pin, item in zip(
            req["arguments"]["materials"],
            data["platform_receipt"]["materials"],
            strict=True,
        ):
            if item["name"] == "title.txt":
                assert item["text"] == output["value"]["title"]
                file = "partial"
            elif item["name"] == "proof.png":
                assert item["needs_review"] and any(
                    "2.50" in word["text"] for word in item["words"]
                )
                file = "image"
            else:
                continue
            source = api.read(file)["cmd"]["materials"][0]
            local = c.call(
                "material.describe", **target, material_id=pin["material_id"]
            )
            assert source["project_id"] == scope["project_id"]
            assert local["project_id"] == target["project_id"]
            assert (
                local["sha256"] == pin["sha256"] == item["sha256"] == source["sha256"]
            )
            found[file] = {
                "record": row["id"],
                "turn": req["caller"]["turn_id"],
                "sha256": item["sha256"],
                "source": source,
                "target": local,
                "receipt": item,
            }
    assert set(found) == ({"partial"} if handoff else {"partial", "image"})
    api.save("actual-reads", found)
    api.save("output", output)
    print("Verified output and native material receipts", output["value"])
    for i in (1, 0):
        rec = current["tickets"][i]
        row = rec["value"]
        if row["status"] == "reported" and approve:
            if not i:
                assert inner["status"] == "accepted"
            cmd = {
                **[scope, broker][i],
                "command_id": uuid4().hex,
                "delegation_id": row["id"],
                "expected_revision": rec["revision"],
                "report_digest": row["report_digest"],
            }
            ack = c.call("workflow.delegation.review", **cmd)
            assert ack == c.call("workflow.delegation.review", **cmd)
            api.save(f"review-{i}", {"cmd": cmd, "receipt": ack})
            return
    if outer["status"] == inner["status"] == "accepted" and all(
        v["runtime"]["status"] == "completed" for v in current["views"]
    ):
        from intake_evidence import usage

        api.save("usage", usage(c, target, root))
        api.save(
            "verified",
            {
                "roots": current["roots"],
                "ids": [outer["id"], inner["id"]],
                "session": session,
                "actual": output["value"],
                "answer_subject": outer["last_answer"]["subject"],
                "answer_count_per_ticket": len(expected),
                "inspections": found,
                "review": "synthetic operator",
                "turns": [
                    {"id": t["id"], "status": t["status"]} for t in page["turns"]
                ],
            },
        )
