"""Judge one recorded run against the five standards. Pure functions over run.jsonl rows.

The verdict says only what the recording shows. A standard the run gave no occasion to test
is "untested", never "met".
"""
import json
from collections import Counter

MET, MISSED, UNTESTED = "met", "missed", "untested"
LABEL = {MET: "满足", MISSED: "不满足", UNTESTED: "本轮没有证据"}
# What people do in an interactive run: decide, answer, and confirm the first order.
DECISIONS = {"workflow.step.approve", "workflow.step.confirm", "workflow.step.human_review", "workflow.step.input",
             "workflow.decision.resolve", "interaction.answer", "service.respond"}
# What an operator who drives by hand does for every step. A repair is still an intervention.
DRIVING = {"workflow.step.dispatch", "workflow.step.accept", "workflow.complete"}
# Under these drivers no manager decides for the submitter, so people decide in a silent run too.
UNMANAGED = {"manual", "rust"}
# The platform records the silent authorization as the submitter's own command.
SUBMISSION = {"workflow.approval.grant"}
# Each of these examines the same package; a second execution is the same check done twice.
CHECKS = ("verify_delivery", "build", "acceptance", "release", "publish", "handover")
STEP_DONE = {"completed"}
ACTIVE = {"running", "waiting_input", "waiting_confirmation"}
MANAGER_STOPPED = {"failed", "needs_reconciliation", "needs_attention", "blocked"}


def rows(path):
    return [json.loads(line) for line in path.read_text().splitlines() if line.strip()]


def of(recording, kind):
    return [row for row in recording if row["kind"] == kind]


def executions(recording):
    """The last state of every execution, in the order they started."""
    last = {}
    for row in of(recording, "step"):
        previous = last.get(row["execution"], {})
        last[row["execution"]] = {**row, "limited": row["limited"] or previous.get("limited", False)}
    return sorted(last.values(), key=lambda row: row.get("started") or row["at"])


def expected(mode, driver):
    """The commands people give in such a run, for the team that asks and for the one that develops."""
    decisions = DECISIONS if mode == "interactive" else set()
    asking = decisions | (DECISIONS if driver in UNMANAGED else set()) | (DRIVING if driver == "manual" else set())
    return {"onboarding": SUBMISSION | asking, "software": SUBMISSION | decisions}


def interventions(recording, mode, driver="agent_auto"):
    allowed = expected(mode, driver)
    # The last row of one command counts: an earlier recorder did not say who issued it.
    commands = {(row["at"], row["command"], row["target"]): row for row in of(recording, "operator")}.values()
    started, found = set(), []
    for row in commands:
        # The platform starts each workflow once in the submitter's name; a second start is somebody's.
        again = row["command"] == "workflow.start" and row["target"] in started
        if row["command"] == "workflow.start":
            started.add(row["target"])
        if row["command"] not in allowed[row["side"]] and (again or row.get("by") != "platform"):
            found.append(row)
    return found


def restarts(recording):
    """Times another Host process answered on the port."""
    pids = [row["pid"] for row in of(recording, "host") if row.get("pid")]
    return sum(1 for before, after in zip(pids, pids[1:]) if before != after)


def repeated(recording):
    """Steps executed more than once, with how often and how many of those failed.

    The platform shows only the latest execution of a step. Its round and sequence still tell
    that there were earlier ones, also when the recorder was not there to see them.
    """
    count, failed = Counter(), Counter()
    for row in executions(recording):
        key = (row["side"], row["step"])
        count[key] = max(count[key] + 1, row["round"] + row["sequence"] - 1)
        failed[key] += row["status"] not in STEP_DONE | ACTIVE
    return {key: {"executions": n, "failed": failed[key]} for key, n in count.items() if n > 1}


def finished(recording):
    status = {row["id"]: row["status"] for row in of(recording, "request")}
    return list(status.values())[-1:] == ["completed"]


def stops(recording):
    """Manager states in which nobody drives the run, and requests that wait for a person."""
    managers = [f"{row['side']} 主管 {row['status']}：{row['reason']}" for row in of(recording, "manager")
                if row["status"] in MANAGER_STOPPED]
    return managers + ["申请在等人处理" for row in of(recording, "request") if row.get("needs_person")]


def after_limit(recording):
    """Whether a step that waited for quota went on, or None when no limit was met."""
    limited = [row for row in executions(recording) if row["limited"]]
    return all(row["status"] in STEP_DONE for row in limited) if limited else None


def drivers(recording):
    """The drivers of the onboarding workflow in the order they took over."""
    modes = [row["mode"] for row in of(recording, "driver")]
    return [mode for before, mode in zip([None, *modes], modes) if mode != before]


def judge(recording, mode="silent", planned_restarts=0, driver="agent_auto"):
    done, hands, drove = finished(recording), interventions(recording, mode, driver), drivers(recording)
    attended = mode == "interactive" or driver in UNMANAGED
    unplanned = max(0, restarts(recording) - planned_restarts)
    again, stopped, limit = repeated(recording), stops(recording), after_limit(recording)
    checks = {key: value for key, value in again.items() if key[0] == "onboarding" and key[1] in CHECKS}
    alone = done and not hands and not unplanned

    def verdict(met, reason):
        return {"state": MET if met else MISSED, "reason": reason}

    commands = "、".join(f"{name} {n} 次" for name, n in Counter(row["command"] for row in hands).items()) or "无"
    named = "、".join(f"{side}/{step} {value['executions']} 次" for (side, step), value in again.items()) or "无"
    standards = {
        "1": verdict(alone, f"流程{'已' if done else '未'}完成，人工操作：{commands}，计划外重启 {unplanned} 次"),
        "2": verdict(done and not checks, "重复执行的检查步骤：" + ("、".join(step for _, step in checks) or "无")
                     + "。跨团队是否复用同一份回执不在此判定"),
        "3": verdict(done and not again, f"执行超过一次的步骤：{named}"),
        "4": verdict(alone and (attended or not stopped), "停下等人的情形：" + ("；".join(dict.fromkeys(stopped)) or "无")),
        "5": {"state": UNTESTED, "reason": "本轮没有遇到模型额度限制"} if limit is None
        else verdict(limit and not hands, "遇到额度限制后" + ("自动继续" if limit and not hands else "没有自动继续，或有人工操作")),
    }
    return {"finished": done, "autonomous": alone, "interventions": len(hands), "unplanned_restarts": unplanned,
            "executions": len(executions(recording)), "failed_executions": sum(v["failed"] for v in again.values()),
            "refusals": len(of(recording, "refusal")), "standards": standards,
            "driver": driver, "drivers": drove,
            "passed": all(item["state"] != MISSED for item in standards.values()) and drove[:1] in ([], [driver])}


def refusals(recording):
    """Refused tool calls per step and code, most frequent first."""
    names = {row["execution"]: row["step"] for row in of(recording, "step")}
    return Counter((row["side"], names.get(row["execution"], "主管"), row["code"] or uncoded(row)) for row in of(recording, "refusal")).most_common()


def uncoded(row):
    """A failure without a platform code: the agent's own command or file read, or something else."""
    own = row.get("tool") and not row["tool"].startswith("devdesk_")
    return f"Agent 自己的 {row['tool']} 没有成功" if own else "其他"


def autonomy(result):
    if not result["autonomous"]:
        return "有这种方式规定以外的人工操作，或没有完成" if result["driver"] in UNMANAGED else "不是无人干预完成"
    return "人只做了这种方式规定的操作" if result["driver"] in UNMANAGED else "全程无人干预"


def driving(result):
    drove = result["drivers"]
    if not drove:
        return ""
    wrong = "" if drove[0] == result["driver"] else f"，与要求的 {result['driver']} 不符"
    return f"接入流程的调度方式：{'，后切换为 '.join(drove)}{wrong}。"


def report(result, recording, baseline=None):
    minutes = (recording[-1]["at"] - recording[0]["at"]) / 60000 if recording else 0
    lines = [f"# 端到端验收：{'通过' if result['passed'] else '不通过'}", "",
             f"记录跨度 {minutes:.0f} 分钟。流程{'已' if result['finished'] else '未'}完成，"
             f"{autonomy(result)}。{driving(result)}", "", "| 标准 | 判定 | 依据 |", "|---|---|---|"]
    lines += [f"| {key} | {LABEL[item['state']]} | {item['reason'].replace('|', '/')} |" for key, item in result["standards"].items()]
    lines += ["", "| 指标 | 本轮 |" + (" 基线 |" if baseline else ""), "|---|---:|" + ("---:|" if baseline else "")]
    for key, title in (("interventions", "人工操作"), ("unplanned_restarts", "计划外重启"), ("executions", "步骤执行次数"),
                       ("failed_executions", "失败的执行"), ("refusals", "被拒绝的请求")):
        lines.append(f"| {title} | {result[key]} |" + (f" {baseline[key]} |" if baseline else ""))
    if found := refusals(recording):
        lines += ["", "| 团队 | 步骤 | 错误码 | 被拒次数 |", "|---|---|---|---:|"]
        lines += [f"| {side} | {step} | {code} | {n} |" for (side, step, code), n in found]
    return "\n".join(lines) + "\n"
