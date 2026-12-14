"""Structured trigger evidence for the engineering trial, shared by both subjects."""

import hashlib
import json
from pathlib import Path

FIELDS = {
    "actual_prefix": {"type": "string", "minLength": 1, "maxLength": 1},
    "rule_prefix": {"type": "string", "minLength": 1, "maxLength": 1},
    "matched": {"type": "boolean"},
    "reason": {"type": "string", "enum": ["PREFIX_EQUAL", "NO_MATCH"]},
    "extra_check": {"type": "boolean"},
}
BRANCHES = [
    {
        "properties": {
            "rule_prefix": {"not": {"const": "-"}},
            "matched": {"const": True},
            "reason": {"const": "PREFIX_EQUAL"},
            "extra_check": {"const": True},
            "mapped_target": {"not": {"const": "-"}},
            "legacy_mapping_result": {"enum": ["MATCH", "DIFF"]},
        }
    },
    {
        "properties": {
            "matched": {"const": False},
            "reason": {"const": "NO_MATCH"},
            "extra_check": {"const": False},
            "mapped_target": {"const": "-"},
            "legacy_mapping_result": {"const": "SKIPPED"},
        }
    },
]
INSTRUCTIONS = (
    "先判定条件，再决定是否核对映射。actual_prefix 照录登记编号的首字符。"
    "rule_prefix 只从本轮正式装载的个人方法中查找明确规定的触发首字符；"
    "若没有明确规则，rule_prefix 填单个减号 -。不能从任务名称、编号示例、列内容或列差异推测规则。"
    "仅在 rule_prefix 非减号且与 actual_prefix 区分大小写完全相等时，matched=true，reason 填 PREFIX_EQUAL。"
    "其他情况都填 matched=false，reason 填 NO_MATCH。即使不命中，也照录已定义的 rule_prefix。"
    "extra_check 必须等于 matched。未命中立即跳过，不做映射比较。提交前逐项复核这两次相等判断。"
)


def expected_basis(code, triggered):
    # Oracle for sealed checks only. No rule value or case answer enters the workflow.
    return {
        "actual_prefix": code[0],
        "matched": triggered,
        "reason": "PREFIX_EQUAL" if triggered else "NO_MATCH",
    }


def consistent(receipt, code, loaded_prefix):
    """Inspect an already sealed output. Never construct or repair an Agent result."""
    actual = receipt["actual_prefix"]
    rule = receipt["rule_prefix"]
    hit = rule != "-" and actual == rule
    return (
        actual == code[0]
        and rule == loaded_prefix
        and receipt["matched"] is hit
        and receipt["extra_check"] is hit
        and receipt["reason"] == ("PREFIX_EQUAL" if hit else "NO_MATCH")
        and (receipt["mapped_target"] != "-") is hit
        and (receipt["legacy_mapping_result"] != "SKIPPED") is hit
    )


def evidence(folder: Path):
    """Bind the human feedback to a prior failed Agent output and immutable receipt."""

    def read(filename):
        return json.loads((folder / filename).read_text())

    prior = read("request.json")
    [row] = [
        item
        for item in read("observations.json")
        if item["code"] == "H11" and item["candidate"] and not item["passed"]
    ]
    [sample] = [x for x in prior["verification"] if x["run_id"] == row["run_id"]]
    value = row["value"]
    if (
        prior.get("outcome") != "inconclusive"
        or sample["passed"]
        or sample["agent_output"]["output_id"] != row["output_id"]
        or sample["measurement"]["ordinal"] != row["ordinal"]
        or value["extra_check"] is not True
        or "不匹配" not in value["reason"]
        or not sample["agent_output"]["agent_revision_id"].startswith(
            "workflow-improvement-"
        )
    ):
        raise ValueError("Expected the prior contradictory H11 receipt")
    for observation in sample["observations"]:
        raw = json.dumps(value[observation["pointer"][1:]]).encode()
        if hashlib.sha256(raw).hexdigest() != observation["output"]["digest"]:
            raise ValueError("Prior observation changed")
    # The free-text reason was not among the old frozen assertions. Check it
    # against the original recorded Agent turn as well.
    session = read(f"mismatch{row['ordinal']}.json")
    replies = [e["content"] for e in session["events"] if e["kind"] == "assistant"]
    if (
        session["session"]["id"] != sample["agent_output"]["session_id"]
        or json.loads(replies[-1])["outputs"]["receipt"] != value
    ):
        raise ValueError("Agent receipt and failure evidence disagree")
    return {
        "request": read("admission.json")["workflow_improvement_id"],
        "run": row["run_id"],
        "output": row["output_id"],
        "value": value,
    }


def feedback(prior):
    return (
        f"上次真实试验的 H11 回执（{prior['output']}）记录了「{prior['value']['reason']}」，"
        "却写了 extra_check=true 并对目标列做了额外比较。请分析这处自相矛盾，"
        "提出可逐项复核的通用条件。先独立记录适用规则及编号首字符、是否命中与依据，"
        "再据此决定是否执行映射，确保判定和执行记录始终一致。只描述通用规则，"
        "不要在工作方法正文中写样例编号、输出编号或单个样例的答案。"
    )
