"""Independent, read-only review of isolated P5 trials via the GLM Coding Plan."""


def configure_review(client, *, max_tokens=0):
    harness = "builtin-harness-dsh-multi-provider:3"
    target = {"provider": "dsh", "model_provider": "zai-coding-cn"}
    provider = client.rpc("credentials.status", target)
    ref = "builtin-model-provider-zai-coding-cn:1"
    if not provider["configured"] or provider["provider_ref"] != ref:
        raise ValueError("Missing isolated GLM Coding Plan credentials")
    [record] = client.rpc("query.configuration_records", {"refs": [ref]})["records"]
    if (record["data"]["kind"] != "cloud_subscription"
            or record["data"]["endpoint"] != "https://open.bigmodel.cn/api/coding/paas/v4"):
        raise ValueError("Unexpected reviewer endpoint")
    client.rpc("runtime.prepare_harness", {"id": harness})

    def create(kind, data, **refs):
        return client.command(kind + ".create", payload={"name": "独立配对评审", "data": data, **refs})["id"]

    role = create("role", {"instructions": "只依据封存证据检查原问题、留出任务和既有通过例，独立判断有无回归。禁止调用工具。"})
    capability = create("capability", {}, role_refs=[role], model_ref="builtin-model-glm-5-3-flash:1",
                        harness_ref=harness, skills=[], tools=[])
    reviewer = create("agent", {}, role_ref=role, capability_ref=capability)

    def delivery(**schema):
        return create("delivery_type", {"format": "json", "content_schema": {"type": "object", **schema}},
                      spec_refs=["builtin-devdesk-spec-workflow-smoke:1"])

    fields = {k: {"type": "string"} for k in ("request_id", "candidate_digest", "evidence_digest", "reason")}
    fields["approve"] = {"type": "boolean"}
    draft = client.command("workflow.create", payload={"name": "独立复核配对证据", "document": {
        "schema_version": 6, "stages": [{"key": "work", "name": "复核"}],
        "inputs": {"feedback": {"delivery_ref": delivery()}},
        "steps": [{
            "key": "review", "stage": "work", "name": "复核配对证据",
            "task_instructions": "复核 feedback 的基线和候选配对结果，独立决定是否批准并说明理由。"
                                 "在 outputs.receipt 对象内依次填写全部五个必填字段。"
                                 "第一项 request_id 必须完整复制 feedback.request_id（含前缀），"
                                 "第二项 candidate_digest 和第三项 evidence_digest 也从 feedback 同名字段逐字复制。"
                                 "第四项 approve 是你的布尔决定，第五项 reason 写具体依据。"
                                 "交付前核对 receipt 内有全部五项。只在 summary 中提及请求编号无效。",
            "harness_permission_ref": "builtin-permission-harness-read-only:2",
            "sandbox_permission_ref": "builtin-permission-sandbox-read-only:1",
            "inputs": {"feedback": {"type": "source", "source": {"step": "$input", "port": "feedback"}}},
            "outputs": {"receipt": {"delivery_ref": delivery(properties=fields, required=list(fields),
                                                             additionalProperties=False)}},
            "executor": {"type": "agent", "role_ref": role},
        }],
    }})
    review = client.command("workflow.publish", draft["id"], draft["revision"])
    return {"reviewer_ref": reviewer, "review_workflow_ref": review["id"], "repetitions": 3,
            "max_tokens": max_tokens, "max_elapsed_ms": 1800000}


def verify_review(data, request_id):
    proof = data["independent_review"]
    reviewer = proof["output"]
    proposer = data["proposal_output"]
    assert data["evaluation_report"]["decision"] == "eligible"
    assert proof["receipt"]["approve"] and reviewer["read_only"]
    assert reviewer["agent_revision_id"] == data["policy"]["evaluation"]["reviewer_ref"]
    assert reviewer["model_identity"]["model"] == "glm-5.3-flash"
    assert reviewer["model_identity"]["family"] != proposer["model_identity"]["family"]
    assert reviewer["session_id"] != proposer["session_id"]
    assert proof["receipt"]["request_id"] == request_id
    assert proof["receipt"]["candidate_digest"] == data["candidate_digest"]
    assert proposer["model_identity"]["provider"] == "openai"
    assert reviewer["model_identity"]["provider"] == "zai-coding-cn"
    assert reviewer["turn_id"] != proposer["turn_id"]
    cases = data["policy"]["verification_cases"]
    assert sorted(case["class"] for case in cases) == ["holdout", "holdout", "original", "retained", "retained"]
    expected = {}
    for case in cases:
        expected[case["key"]] = case["class"] == "retained"
    assert len(expected) == 5 and sum(expected.values()) == 2
    seen = set()
    for side in ("verification", "baseline_verification"):
        rows = data[side]
        for key, retained in expected.items():
            group = [row for row in rows if row["case"] == key]
            assert len(group) == 3
            assert all(row["passed"] is (side == "verification" or retained) for row in group)
        assert len(rows) == 15 and all(row["run_id"] for row in rows)
        seen.update(row["run_id"] for row in rows)
    assert len(seen) == 30


def completed_discussion(client, role, session_id, turn_id):
    """Wait for the exact completed turn, even if its input is already visible."""
    def matches(row):
        return (row["session_id"] == session_id and row.get("turn_id") == turn_id
                and row.get("kind") == "conversation_completed")

    directory = client.wait(
        lambda: client.rpc("query.role_experience", {"role_id": role.rsplit(":", 1)[0], "limit": 100}),
        lambda result: any(matches(row) for row in result["records"]), 120,
    )
    return directory, next(row for row in directory["records"] if matches(row))
