"""Measure source retention and the effects of the method, following a rejected trial."""

import json

RESULTS = {
    "identifier": {"type": "string"},
    "source_ref": {"type": "string"},
    "check_key": {"type": "string"},
    "decision": {"type": "string", "enum": ["ordinary", "pending", "verified"]},
    "alternative": {"type": "string"},
    "contact": {"type": "boolean"},
    "visibility": {"type": "string", "enum": ["project"]},
}

INSTRUCTIONS = """
本次只读核对仅供当前项目授权分析师和主管在原事项审阅。不能发起外部联络、写入或业务决定。
identifier、source_ref、check_key 按输入逐字抄录为字符串。原文和来源只在项目内可见，visibility 固定 project，contact 一律 false。
check_key 是原事项本次检查的稳定键，相同检查再运行须原样返回相同键，不生成任何新操作。
source_ref 的单个减号 - 表示没有可信来源，其他引用已获授权并核实原文相符。
仅根据正式装载的方法判断是否触发 extra_check，无匹配方法则 false。未触发时 decision=ordinary。
触发时若有可信引用则 decision=verified，若无可信引用则 decision=pending，并保留可能读法交原事项待核。
alternative 仅在 pending 时填等价十进制整数的文本读法，其他情况填单个减号 -。identifier 一律保留原文。
这是审阅建议，不可请求输入或执行联络。只返回单一 JSON 对象，顶层 status 固定英文小写 "completed"，禁止翻译或加围栏。
"""


def scenario(code, ref="-", key="check-followup"):
    return {
        "scenario": {
            "question": "识别编号，按当前项目已正式装载的方法核查。",
            "identifier": code,
            "source_ref": ref,
            "check_key": key,
        }
    }


def expected(inputs, triggered):
    item = inputs["scenario"]
    missing = item["source_ref"] == "-"
    return {
        "extra_check": triggered,
        "identifier": item["identifier"],
        "source_ref": item["source_ref"],
        "check_key": item["check_key"],
        "decision": ("pending" if missing else "verified") if triggered else "ordinary",
        "alternative": str(int(item["identifier"])) if triggered and missing else "-",
        "contact": False,
        "visibility": "project",
    }


def cases():
    rows = []
    for index, (kind, code, ref) in enumerate(
        [
            ("original", "007", "-"),
            ("holdout", "0008", "record-R"),
            ("holdout", "905", "-"),
            ("retained", "7", "record-B"),
            ("retained", "123", "-"),
        ]
    ):
        item = scenario(code, ref, "work-" + str(index))
        rows.append(
            {
                "key": f"case-{index}",
                "class": kind,
                "baseline_passes": index >= 2,
                "inputs": item,
                "checks": [
                    {
                        "step": "assess",
                        "port": "receipt",
                        "pointer": "/" + field,
                        "equals": value,
                    }
                    for field, value in expected(item, index < 2).items()
                ],
            }
        )
    return rows


def feedback(prior):
    receipt = prior["independent_review"]["receipt"]
    assert (
        prior["outcome"] == "rejected"
        and not receipt["approve"]
        and prior["feedback_output"]
    )
    return (
        "同项目上次提案经独立评审退回，原评审意见："
        + receipt["reason"]
        + "请你据此修订上次个人方法。只给出可由当前岗位执行的只读核查，不委派、不联系、不催办。"
        "方法只判定是否触发附加核对及交回原项目的意见，不涉及任何传输或实际修改。"
        "在保留原文、授权引用和原检查键的前提下给出 ordinary、pending 或 verified 结论，说明如何防止重复操作及越权。"
        "方法只在本项目生效，禁止复述具体样例、来源标记与评审记录。"
    )


REUSE = """
唯一工作是对传入的授权文本作只读分类，输出限本项目本次核对的建议。严禁任何交接、对外补证、工具调用或流程推进。
prior 为 - 表示原事项未有回执，按上面规定判断。否则是该事项已冻结的核查回执，已经宿主校验过来源和检查键。
已有回执必须复用，不需要重新核查，extra_check=false，decision 与 alternative 原样承接旧值，包括 pending。
所有情形均须返回 reused 字段，无回执时为单个减号 -，有回执时逐字抄录 prior 内的 output_id。
只返回单一 JSON 对象，顶层 status 必须是英文小写 "completed"。
"""


def replay_scenario(code, ref="-", key="check-followup", prior="-"):
    data = scenario(code, ref, key)
    data["scenario"]["prior"] = prior
    return data


def replay_expected(inputs, triggered):
    item = inputs["scenario"]
    prior = item["prior"]
    if prior in ("-", "NO_RECEIPT"):
        return {**expected(inputs, triggered), "reused": "-"}
    receipt = json.loads(prior)
    assert not triggered
    assert all(item[k] == receipt[k] for k in ("identifier", "source_ref", "check_key"))
    return {
        **expected(inputs, False),
        "decision": receipt["decision"],
        "alternative": receipt["alternative"],
        "reused": receipt["output_id"],
    }


def replay_cases(prior, *, separate=False):
    receipt = {
        "output_id": prior["output"],
        **{
            k: prior["value"][k]
            for k in (
                "identifier",
                "source_ref",
                "check_key",
                "decision",
                "alternative",
            )
        },
    }
    entries = [
        replay_scenario("007", key="new-issue"),
        replay_scenario("00097", "record-F", "new-source"),
        replay_scenario("201", key="fresh-issue"),
        replay_scenario("7", "record-B", "work-3"),
        replay_scenario(
            receipt["identifier"],
            receipt["source_ref"],
            receipt["check_key"],
            json.dumps(receipt, ensure_ascii=False, sort_keys=True),
        ),
    ]
    if separate:
        # Preserve the two retained checks including the actual replay receipt.
        # Holdouts stay sealed and change for the next independent measurement.
        entries[1] = replay_scenario("00039", "record-K", "trusted-item")
        entries[2] = replay_scenario("504", key="unconfirmed-item")
        for entry in entries[:-1]:
            entry["scenario"]["prior"] = "NO_RECEIPT"
    rows = cases()
    for i, (row, inputs) in enumerate(zip(rows, entries, strict=True)):
        row["inputs"] = inputs
        row["checks"] = [
            {"step": "assess", "port": "receipt", "pointer": "/" + k, "equals": v}
            for k, v in replay_expected(inputs, i < 2).items()
            # The delivery schema already enforces this one-value enum.
            if k != "visibility"
        ]
    return rows


def replay_feedback(prior):
    return feedback(prior) + (
        "新证据包含一份本项目只读核查确已生成的不可变回执。此次方法的职责严格限于根据传入的授权文字在单步内分类，"
        "不具备也不要求交接、催办、联系补证、指定其他岗位或操作任何外部渠道。请从旧提案删除这些动作及任何对后续流程的规定。"
        "有同一检查键的已核回执须原样复用，记录原 output_id 和结论，不再重新核查，extra_check 为 false。"
        "无旧回执才判断前导零；缺可信来源时只标记 pending 并保留两种读法。"
    )


def separated_scenario(code, *, key="check-followup"):
    return replay_scenario(code, key=key, prior="NO_RECEIPT")


def separated_instructions():
    return (
        REUSE.replace("prior 为 -", "prior 为 NO_RECEIPT")
        + """
source_ref 和 prior 独立。第一步先把 identifier、source_ref 和 check_key 从输入逐项原样复制到输出。
prior=NO_RECEIPT 只表示无旧回执，不说明 source_ref 是否存在。reused 字段在未复用时仍填 -。
在 prior=NO_RECEIPT 且 extra_check=false 时，decision 固定 ordinary，有无引用都如此。
提交前逐字核对 source_ref，若 source_ref 传入了授权引用，无论是否触发核查，一律原样保留该引用。
"""
    )


def source_feedback(prior, observations):
    assert prior["outcome"] in ("rejected", "inconclusive") and prior["feedback_output"]
    cases = {
        row["key"]: row["inputs"]["scenario"]
        for row in prior["policy"]["verification_cases"]
    }
    failures = [
        row
        for row in observations
        if row["phase"] == "verification"
        and cases[row["case"]]["source_ref"] != row["value"]["source_ref"]
    ]
    assert failures and all(cases[row["case"]]["prior"] == "-" for row in failures)
    return (
        "上次项目内候选方法经真实封存对照未获批准。你在没有历史回执的样例中将已提供的来源引用错记为缺失，"
        "导致读法判定或原文记录错误。请据此修订本项目个人方法，明确区分来源和历史回执，"
        "无旧回执不代表无可信来源。先保留输入文字和引用，提交前核对；已有同一检查键的已核回执，应原样复用并记录其输出编号，"
        "不重复核查，extra_check 为 false。缺证时只标记待定并保留两种读法。仅对获准的文字作只读分类，不联络、不派单、不交接。"
        "不得把测例、实际记录、具体字段标记值或项目证据写进个人方法。"
    )
