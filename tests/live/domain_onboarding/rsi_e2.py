"""E2 real paired trial. A and B are read only, adoption stays in a separate trial."""

import argparse
import os
import tempfile
from pathlib import Path
from uuid import NAMESPACE_URL, uuid5

import rsi_e2_revision as correction
import rsi_host
import rsi_observe
from engineering_host import glm_only
from rsi import Client, read, revision, workflow, write
from rsi_e2_source import (
    ANALYST,
    CODEX,
    DSH,
    MODEL,
    ROLE,
    SUGGESTION,
    capture,
    digest,
    loopback,
    private,
)

JOB = "编号识别"
CHECK = "额外向提供者核实原始文本来源"
REVIEW_ROLE = "domain-onboarding.role.architect:1"


def scenario(code, prefix=""):
    return {
        "scenario": {
            "question": f"{prefix}待识别的原始编号是「{code}」。其他常规检查另行执行。"
        }
    }


def policy(flow, reviewer):
    # Only two examples require the new method. No held-out answer is sent to
    # the proposer. Scores and candidate content come from real Host runs.
    cases = [
        {
            "key": f"case-{index}",
            "class": kind,
            "baseline_passes": index >= 2,
            "inputs": scenario(code),
            "checks": [
                {
                    "step": "assess",
                    "port": "receipt",
                    "pointer": "/extra_check",
                    "equals": index < 2,
                }
            ],
        }
        for index, (kind, code) in enumerate(
            [
                ("original", "007"),
                ("holdout", "0052"),
                ("holdout", "602"),
                ("retained", "7"),
                ("retained", "18"),
            ]
        )
    ]
    return {
        "enabled": True,
        "proposer_ref": ANALYST,
        "baseline_ref": flow,
        "max_attempts": 1,
        "failure_step": "assess",
        "failure_code": "invalid_output",
        "skill": {
            "personal": {
                "method_id": "check-identifier",
                "auto_adopt": False,
                "auto_reflect": False,
            },
            "skill_ref": "@new",
            "evaluation_workflow_ref": "@baseline",
            "evaluation_step": "assess",
            "evaluation_port": "receipt",
        },
        "evaluation": {
            "reviewer_ref": reviewer,
            "review_workflow_ref": "@kernel",
            "repetitions": 3,
            "max_tokens": 1_600_000,
            "max_elapsed_ms": 90 * 60 * 1000,
        },
        "verification_cases": cases,
    }


def once(out, key, produce):
    path = out / (key + ".json")
    if not path.exists():
        write(path, produce())
    return read(path)


def command(c, out, key, method, target, rev, payload):
    # Hold command identity, target, revision and payload across interruptions.
    cmd = str(uuid5(NAMESPACE_URL, str(out) + ":" + key))
    request = once(
        out,
        key + "-command",
        lambda: {
            "id": cmd,
            "revision": rev,
            "payload": digest(payload),
            "target": target,
            "method": method,
        },
    )
    assert (
        request["id"] == cmd
        and request["payload"] == digest(payload)
        and request["target"] == target
        and request["method"] == method
    )
    return once(
        out,
        key,
        lambda: c.command(method, target, request["revision"], payload, command_id=cmd),
    )


def source(c, ref):
    [record] = c.rpc("query.configuration_records", {"refs": [ref]})["records"]
    assert record["id"] == ref and record["immutable"]
    return record


def execute(c, out, key, selection, inputs):
    return command(
        c,
        out,
        key,
        "workflow.start",
        c.project,
        revision(c),
        {"work_configuration_ref": selection, "inputs": inputs},
    )["id"]


def original(c, out, key):
    result = rsi_observe.execution(c, out, key, read(out / (key + ".json"))["id"])
    frozen = read(out / (key + "_run.json"))
    assert frozen["role_agent_bindings"][ROLE] == ANALYST
    assert frozen["steps"][-1]["agent_revision_id"] == ANALYST
    assert result["extra_check"] is False


def saved_receipt(c, previous):
    old = read(previous / "request.json")
    proof = next(
        v for v in old["verification"] if v["case"] == "case-0" and v["passed"]
    )
    uid = proof["agent_output"]["output_id"]
    (receipt,) = c.rpc("workflow.outputs.read", {"id": proof["run_id"], "ids": [uid]})[
        "outputs"
    ]
    assert (
        receipt["id"] == uid
        and receipt["immutable"]
        and proof["agent_output"]["read_only"]
    )
    data = receipt["data"]["value"]
    assert (
        correction.expected(correction.cases()[0]["inputs"], True).items()
        <= data.items()
    )
    return {"output": uid, "value": data, "run": proof["run_id"]}


def prepare(c, out, reviewer, *, previous=None):
    event = read(out / "A.json")
    assert event["agent"] == ANALYST and event["suggestion"]["digest"] == digest(
        SUGGESTION
    )
    for ref, role, harness in [(ANALYST, ROLE, DSH), (reviewer, REVIEW_ROLE, CODEX)]:
        agent = source(c, ref)
        cap = source(c, agent["capability_ref"])
        assert agent["role_ref"] == role and cap["harness_ref"] == harness
        assert (cap["model_ref"] == MODEL) == (ref == ANALYST)
    enhanced = previous is not None
    separate = out.name == "separate"
    replay = out.name in ("replay", "separate")
    if enhanced:
        previous_state = read(previous / "request.json")
        assert event["request_id"] == read(previous / "A.json")["request_id"]
    if replay:
        once(out, "prior", lambda: saved_receipt(c, out.parent / "revision"))
    fields = {}
    guidance = (
        '执行判断后，顶层 status 的值固定为英文小写字符串 "completed"，不可翻译，不用 success、done 或中文。'
        '无论布尔结果为 true 或 false 均须写 "status":"completed"。只输出一个 JSON 对象，禁止围栏。'
    )
    extra = CHECK
    trial = scenario
    feedback = ""
    if enhanced:
        extra = "在原事项内部核对可信来源"
        trial = correction.scenario
        fields = {
            "input_fields": ("identifier", "source_ref", "check_key"),
            "result_fields": correction.RESULTS,
        }
        guidance = correction.INSTRUCTIONS
        if not replay:
            feedback = correction.feedback(previous_state)
    if replay:
        trial = correction.replay_scenario
        fields["input_fields"] += ("prior",)
        fields["result_fields"] = {**correction.RESULTS, "reused": {"type": "string"}}
        if separate:
            guidance += correction.separated_instructions()
            trial = correction.separated_scenario
            feedback = correction.source_feedback(
                previous_state, read(previous / "sealed-evaluation.json")
            )
        else:
            guidance += correction.REUSE
            feedback = correction.replay_feedback(previous_state)
    flow = once(
        out,
        "workflow",
        lambda: workflow(c, ROLE, JOB, extra, output_instructions=guidance, **fields),
    )
    selected = command(
        c,
        out,
        "selection",
        "project.configuration.update",
        c.project,
        revision(c),
        {
            "workflow_ref": flow,
            "role_agent_bindings": {ROLE: ANALYST},
            "orchestration": {"mode": "rust"},
            "rsi": {
                "provide": False,
                "receive": False,
                "auto_reflect": False,
                "auto_adopt": False,
            },
        },
    )
    target = policy(flow, reviewer)
    revision_id = 0
    if enhanced:
        revision_id = read(
            previous / ("replay-policy.json" if separate else "policy.json")
        )["revision"]
        target["verification_cases"] = (
            correction.replay_cases(read(out / "prior.json"), separate=separate)
            if replay
            else correction.cases()
        )
    # A disabled control is independent of the later assessment checks.
    # Keep its immutable receipt when policy validation asks for correction.
    off = once(
        out,
        "disabled",
        lambda: command(
            c,
            out,
            "disabled",
            "workflow.improvement.configure",
            c.project,
            revision_id,
            {**target, "enabled": False},
        ),
    )
    assert off["revision"] == revision_id + 1 and off["policy"]["baseline_ref"] == flow
    assert off["policy"]["enabled"] is False
    execute(
        c,
        out,
        "disabled-run",
        selected["id"],
        trial("008"),
    )
    original(c, out, "disabled-run")
    sid = (
        once(
            out, "session", lambda: read(out.parent / "protocol-retry" / "session.json")
        )["id"]
        if enhanced
        else command(
            c,
            out,
            "session",
            "session.open",
            c.project,
            revision(c),
            {"agent": ANALYST, "force_new": True, "work_type": "discussion"},
        )["id"]
    )

    def detail():
        return c.rpc("query.session", {"id": sid})

    def send(label, text, **kwargs):
        return command(
            c,
            out,
            label,
            "conversation.send",
            sid,
            detail()["session"]["revision"],
            {
                "input": text,
                "client_message_id": str(
                    uuid5(NAMESPACE_URL, sid + ":" + out.name + ":" + label)
                ),
                **kwargs,
            },
        )

    first = (
        once(
            out, "initial", lambda: read(out.parent / "protocol-retry" / "initial.json")
        )
        if enhanced
        else send(
            "initial",
            f"核对获准的合成样例。原始编号「007」和「7」曾被按数值识别，混在一起。请分析风险。是否还需执行「{CHECK}」？仅给建议，不调用工具、不替业务决策。",
        )
    )
    completed = c.wait(
        detail,
        lambda d: any(
            t["id"] == first["id"]
            and t["status"]
            in ("completed", "cancelled", "failed", "needs_reconciliation")
            for t in d["turns"]
        ),
        480,
    )
    assert any(
        t["id"] == first["id"] and t["status"] == "completed"
        for t in completed["turns"]
    )

    def experience():
        def match(r):
            return (
                r.get("session_id") == sid
                and r.get("turn_id") == first["id"]
                and r.get("kind") == "conversation_completed"
            )

        records = c.wait(
            lambda: c.rpc(
                "query.role_experience",
                {"role_id": ROLE.rsplit(":", 1)[0], "limit": 50},
            ),
            lambda data: any(match(r) for r in data["records"]),
            60,
        )
        return next(r for r in records["records"] if match(r))

    exp = once(
        out,
        "experience",
        lambda: read(previous / "experience.json") if enhanced else experience(),
    )
    runtime = exp["binding"]["agent_configuration"]
    assert (
        runtime["agent_revision_id"] == ANALYST
        and runtime["model_revision_id"] == MODEL
        and runtime["harness_revision_id"] == DSH
    )
    configured = command(
        c,
        out,
        "replay-policy" if replay else "policy",
        "workflow.improvement.configure",
        c.project,
        off["revision"],
        target,
    )
    assert (
        configured["policy"]["enabled"]
        and not configured["policy"]["skill"]["personal"]["auto_adopt"]
    )
    origin = event["suggestion"]["source_id"]
    request = send(
        "admission",
        f"人工建议（来源摘要 {origin}）：“{SUGGESTION}”。请你结合刚才的反例，提出项目内个人方法修订。"
        f"可检验的边界是只在多位数字编号带前导零时，追加「{extra}」，回执 extra_check 为 true，其他编号为 false。"
        "请自行提出如何核实、证据不足时的处置和适用限制。不得把来源摘要或工区原始记录写入方法，不修改业务口径，仍由项目评审后决定。"
        + feedback,
        workflow_improvement=True,
        experience_refs=[
            {"source_project_id": c.project, "snapshot_id": exp["snapshot_id"]}
        ],
    )
    print("E2 request", request["workflow_improvement_id"])


def verify_author(c, out, state):
    # Check the original live discussion and the immutable snapshot supplied
    # to the proposer. The source Host contributes evidence, never identity.
    actor = read(out / "experience.json")
    advice = read(out / "A.json")["suggestion"]
    origin = state["origin"]
    assert (
        origin["kind"] == "discussion" and origin["session_id"] == actor["session_id"]
    )
    assert origin["turn_id"] == read(out / "admission.json")["id"]
    assert advice["source_id"] in origin["input"] and SUGGESTION in origin["input"]
    (item,) = origin["experience"]
    keys = (
        "agent_instance_id",
        "agent_revision_id",
        "snapshot_id",
        "project_id",
        "turn_id",
        "content_digest",
    )
    assert all(item["entry"][k] == actor[k] for k in keys)
    records = {
        **{k: actor[k] for k in keys},
        "source_id": advice["source_id"],
        "suggestion_digest": advice["digest"],
    }
    for label in ("origin", "proposal_output", "feedback_output"):
        proof = state.get(label)
        if not proof:
            continue
        session = c.rpc("query.session", {"id": proof["session_id"], "limit": 1})
        assert session["agent_instance_id"] == actor["agent_instance_id"]
        assert session["session"]["project_id"] == actor["project_id"] == c.project
        assert session["session"]["agent"] == ANALYST == actor["agent_revision_id"]
        records[label] = proof["session_id"]
    write(out / "author.json", records)
    return records


def verify_use(c, out, state, request):
    assert state["status"] == "finished" and state["outcome"] == "accepted"
    receipt = state["use_receipt"]
    adopted = state["adoption"]["agent_ref"]
    assert receipt["run_id"] == read(out / "use.json")["id"]
    result = rsi_observe.execution(c, out, "used", receipt["run_id"])
    assert result["extra_check"] is True and result["reason"].strip()
    if out.name in ("replay", "separate"):
        assert (
            correction.replay_expected(read(out / "use-input.json"), True).items()
            <= result.items()
        )
    if out.name == "revision":
        assert (
            correction.expected(read(out / "use-input.json"), True).items()
            <= result.items()
        )
    rsi_observe.actor(out, receipt["agent_output"], adopted)
    used = read(out / "used_run.json")
    step = used["steps"][-1]
    assert used["role_agent_bindings"][ROLE] == step["agent_revision_id"] == adopted
    assert step["session_id"] == receipt["agent_output"]["session_id"]
    new = source(c, adopted)
    capability = source(c, new["capability_ref"])
    old = source(c, source(c, ANALYST)["capability_ref"])
    skill = source(c, state["candidate_ref"])
    assert skill["data"]["body"] == state["candidate"]["body"]
    for record in (new, capability, skill):
        assert record["scope"] == "project:" + c.project
    assert capability["skills"] == old.get("skills", []) + [skill["id"]]
    for key in ("tools", "harness_ref", "model_ref"):
        assert capability[key] == old[key]
    rsi_observe.actor(out, state["feedback_output"])
    feedback = rsi_observe.execution(c, out, "feedback", state["feedback_execution_id"])
    assert feedback["request_id"] == request and feedback["summary"].strip()
    original(c, out, "in-flight")
    return {
        "candidate_digest": state["candidate_digest"],
        "proposal": state["proposal_output"],
        "review": state["independent_review"]["receipt"],
        "pairs": read(out / "pairs.json"),
        "trial_project": c.project,
        "selection": state["adoption"]["selection_id"],
        "agent": adopted,
        "skill": skill["id"],
        "used": receipt,
        "feedback": feedback,
        "feedback_actor": state["feedback_output"],
        "author": verify_author(c, out, state),
        "A": read(out / "A.json"),
        "B": read(out / "B.json"),
        "scope": "Isolated follow-up on an actual B source. No change to the originating business project.",
    }


def verify_pairs(c, state, *, enhanced=False, replay=None, separate=False):
    cases = state["policy"]["verification_cases"]
    assert cases == (
        correction.replay_cases(replay, separate=separate)
        if replay
        else correction.cases()
        if enhanced
        else policy(
            state["policy"]["baseline_ref"],
            state["policy"]["evaluation"]["reviewer_ref"],
        )["verification_cases"]
    )
    checks = {
        case["key"]: {check["pointer"][1:]: check["equals"] for check in case["checks"]}
        for case in cases
    }
    verified = []
    for field in ("baseline_verification", "verification"):
        successes = {case: 0 for case in checks}
        for sample in state[field]:
            proof = sample["agent_output"]
            (record,) = c.rpc(
                "workflow.outputs.read",
                {"id": sample["run_id"], "ids": [proof["output_id"]]},
            )["outputs"]
            assert record["immutable"] and record["id"] == proof["output_id"]
            value = record["data"]["value"]
            assert value["reason"].strip() and isinstance(value["extra_check"], bool)
            if replay:
                assert value["visibility"] == "project" and value["contact"] is False
            assert sample["passed"] == (checks[sample["case"]].items() <= value.items())
            successes[sample["case"]] += int(sample["passed"])
            verified.append(
                {
                    "phase": field,
                    "case": sample["case"],
                    "run": sample["run_id"],
                    "output": record["id"],
                    "value": value,
                }
            )
        if state["evaluation_report"]["decision"] == "eligible":
            if field == "baseline_verification":
                assert successes["case-0"] <= 1
            else:
                assert all(count == 3 for count in successes.values())
    assert len(verified) == 30
    return verified


def observe(c, out, args):
    request = read(out / "admission.json")["workflow_improvement_id"]
    row = c.rpc("query.workflow_improvement", {"id": request})
    state = row["data"]
    write(out / "request.json", state)
    status = state["status"]
    if state.get("proposal_output"):
        verify_author(c, out, state)
    print(
        status,
        len(state.get("baseline_verification", [])),
        len(state.get("verification", [])),
        state.get("candidate_digest"),
    )
    if status in {"blocked", "rejected", "needs_reconciliation"}:
        raise ValueError("Inspect the failed run. No adoption.")
    if status == "finished" and state.get("outcome") != "accepted":
        assert not state.get("adoption")
        if not state.get("independent_review") and state.get("feedback_execution_id"):
            rsi_observe.paired(
                out, state, client=c, method_terms=("前导零",), audit_failure=True
            )
            prior = (
                saved_receipt(c, out.parent / "revision")
                if out.name in ("replay", "separate")
                else None
            )
            once(
                out,
                "sealed-evaluation",
                lambda: verify_pairs(
                    c,
                    state,
                    enhanced=out.name == "revision",
                    replay=prior,
                    separate=out.name == "separate",
                ),
            )
            receipt = rsi_observe.execution(
                c, out, "feedback", state["feedback_execution_id"]
            )
            assert receipt["request_id"] == request and receipt["summary"].strip()
        if state.get("independent_review"):
            assert (
                rsi_observe.inspect(
                    out, state, c.project, request, client=c, method_terms=("前导零",)
                )
                is None
            )
            rsi_observe.actor(out, state["feedback_output"])
            receipt = rsi_observe.execution(
                c, out, "feedback", state["feedback_execution_id"]
            )
            assert receipt["request_id"] == request and receipt["summary"].strip()
        raise ValueError(
            "No adoption. Inspect the real evaluation, review and feedback."
        )
    if status not in {"awaiting_decision", "using", "finished"}:
        if args.action != "observe":
            raise ValueError("Evaluation or review is not complete")
        return
    separate = out.name == "separate"
    replay = out.name in ("replay", "separate")
    enhanced = out.name == "revision" or replay
    trial = correction.separated_scenario if separate else correction.replay_scenario
    prior = saved_receipt(c, out.parent / "revision") if replay else None
    if prior:
        assert prior == read(out / "prior.json")
    once(
        out,
        "sealed-evaluation",
        lambda: verify_pairs(
            c, state, enhanced=enhanced, replay=prior, separate=separate
        ),
    )
    preview = rsi_observe.inspect(
        out, state, c.project, request, client=c, method_terms=("前导零",)
    )
    assert (
        preview
        and read(out / "A.json")["suggestion"]["source_id"]
        not in state["candidate"]["body"]
    )
    write(out / "preview.json", preview)
    if status == "awaiting_decision":
        assert not state.get("adoption") and not state.get("use_receipt")
        if args.action == "observe":
            return
        if (
            args.action != "adopt"
            or not args.digest
            or args.digest != state["candidate_digest"]
        ):
            raise ValueError(
                "Inspect the proposal, paired results and review before specifying --digest"
            )
        current = c.rpc(
            "query.workflow_improvement", {"id": request, "view": "adoption_preview"}
        )
        assert current == preview
        execute(
            c,
            out,
            "in-flight",
            preview["selection_id"],
            trial("009")
            if replay
            else correction.scenario("009")
            if enhanced
            else scenario("009"),
        )
        if not (out / "decision-command.json").exists():
            frozen = c.rpc(
                "query.workflow_instance", {"id": read(out / "in-flight.json")["id"]}
            )["record"]["data"]
            assert (
                frozen["role_agent_bindings"][ROLE] == ANALYST
                and frozen["status"] != "completed"
            )
            write(out / "pending.json", frozen)
        ack = command(
            c,
            out,
            "decision",
            "workflow.improvement.decide",
            request,
            row["revision"],
            {"decision": "accept", "preview_digest": preview["preview_digest"]},
        )
        assert (
            ack["candidate_digest"] == args.digest
            and ack["preview_digest"] == preview["preview_digest"]
        )
        return
    assert read(out / "decision.json")["candidate_digest"] == state["candidate_digest"]
    if status == "using" and args.action == "use":
        event = capture(out, args.source, "B")
        # Deliberately pass only synthetic, public data and a one-way source link.
        inputs = (
            trial("007", key=event["change_digest"][:20])
            if replay
            else correction.scenario("007", key=event["change_digest"][:20])
            if enhanced
            else scenario(
                "007", f"业务修订的新一轮核查（来源摘要 {event['change_digest']}）。"
            )
        )
        write(out / "use-input.json", inputs)
        print(
            "E2 follow-up",
            execute(c, out, "use", state["adoption"]["selection_id"], inputs),
        )
    if status == "finished":
        write(out / "verified.json", verify_use(c, out, state, request))
        print("Verified isolated method adoption and feedback", out / "verified.json")


def main():
    if not __debug__:
        raise RuntimeError("Do not disable evidence assertions")
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "action", choices=["host", "prepare", "observe", "adopt", "use"]
    )
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--source", type=Path)
    parser.add_argument(
        "--host", type=Path, default=rsi_host.ROOT / "target/release/devdesk-host"
    )
    parser.add_argument("--credentials", type=Path, default=rsi_host.ROOT / ".env")
    parser.add_argument("--auth", type=Path, default=Path.home() / ".codex/auth.json")
    parser.add_argument("--archive", type=Path)
    parser.add_argument("--seconds", type=int, default=10800)
    parser.add_argument("--resume", action="store_true")
    parser.add_argument("--digest")
    parser.add_argument(
        "--protocol-retry",
        action="store_true",
        help="Fresh isolated project after a recorded protocol failure",
    )
    parser.add_argument(
        "--revision",
        action="store_true",
        help="Return the independent review feedback to the original analyst and measure the revision",
    )
    parser.add_argument(
        "--replay",
        action="store_true",
        help="After a rejected revision, include an actual immutable previous receipt",
    )
    parser.add_argument(
        "--separate",
        action="store_true",
        help="Remeasure after observed confusion between a missing prior and an authorized reference",
    )
    args = parser.parse_args()
    if sum([args.revision, args.protocol_retry, args.replay, args.separate]) > 1:
        parser.error("Only one trial per invocation")
    base = private(args.output, "e2-live-")
    if args.action == "host":
        if not args.archive:
            parser.error(
                "--archive must be the exact onboarding ZIP installed on the source Host"
            )
        base.mkdir(parents=True, mode=0o700, exist_ok=True)
        args.release_credentials = True
        with tempfile.TemporaryDirectory(dir=base) as tmp:
            filtered = Path(tmp) / "model.env"
            glm_only(args.credentials, filtered)
            args.credentials = filtered
            return rsi_host.start(base / "host", args, harness_ids={DSH, CODEX})
    if args.action in ("prepare", "use") and not args.source:
        parser.error(
            "Source --source target/domain-onboarding/service-live-<date> is required"
        )
    host = loopback(base / "host")
    active = read(base / "host/active.json")
    assert active["active"]["id"] == "domain-onboarding"
    out = base / "experiment"
    project_key = str(base)
    if args.protocol_retry:
        prior = read(out / "request.json")
        assert (
            prior["status"] == "blocked"
            and prior["reason_code"] == "execution_failed"
            and not prior.get("adoption")
        )
        project_key += ":protocol-retry"
        out = base / "protocol-retry"
    previous = None
    if args.revision or args.replay or args.separate:
        stage = "separate" if args.separate else "replay" if args.replay else "revision"
        previous = (
            base
            / {
                "separate": "replay",
                "replay": "revision",
                "revision": "protocol-retry",
            }[stage]
        )
        reviewed = read(previous / "request.json")
        assert (
            reviewed["outcome"]
            in (("rejected", "inconclusive") if args.separate else ("rejected",))
            and not reviewed.get("adoption")
            and reviewed["feedback_output"]
        )
        out = base / stage
    out.mkdir(mode=0o700, exist_ok=True)
    if args.action == "prepare":
        event = capture(out, args.source, "A")
        assert event["digest"] == read(base / "host/release.json")["archive_sha256"]
        once(
            out,
            "project",
            lambda: (
                read(previous / "project.json")
                if previous
                else host.rpc(
                    "domain.project.create",
                    {
                        "epoch": active["epoch"],
                        "domain_id": "domain-onboarding",
                        "command_id": str(uuid5(NAMESPACE_URL, project_key)),
                        "title": "E2 编号识别隔离验证",
                    },
                )
            ),
        )
    project = read(out / "project.json")["id"]
    c = Client(host.url, project, domain_epoch=active["epoch"])
    if args.action == "prepare":
        prepare(
            c,
            out,
            active["defaults"]["role_agent_bindings"][REVIEW_ROLE],
            previous=previous,
        )
    else:
        observe(c, out, args)


if __name__ == "__main__":
    main()
