#!/usr/bin/env python3
"""The ledger of the full acceptance: one row per execution, only ever appended.

  acceptance_ledger.py add L0-01 --result 通过 --how '`check-defaults.sh`' --evidence '日志 L0-01/run.log'
  acceptance_ledger.py check     cases without a conclusion, exit 1 when there is one
  acceptance_ledger.py render    the detail tables for REPORT.md

The cases come from PLAN.md. A group such as `6-1 AK-01 至 AK-14` stands for the cases of that range,
which the cluster acceptance plan describes."""
import argparse
import fcntl
import re
import subprocess
import sys
from collections import Counter
from dataclasses import dataclass
from datetime import date
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
PLAN = ROOT / "docs/plans/main-full-acceptance/PLAN.md"
LEDGER = PLAN.with_name("LEDGER.md")
GROUPS = ROOT / "docs/plans/domain-service-runtime/E2E-ACCEPTANCE.md"
RESULTS = ("通过", "失败", "修复后通过", "未验证", "待授权", "环境无效")
COLUMNS = ("用例", "次", "对应问题", "想证明什么", "做法", "提交", "日期", "结果", "依据", "问题")
SECTION = "## 执行记录"
STAGE = re.compile(r"^### 阶段 (\d+)[\s　]*(.*)")
PURPOSE = ("想证明什么", "要回答的问题")
CASE = r"(?:[A-Z][A-Z0-9]*-\d+|\d+-\d+)"


@dataclass(frozen=True)
class Case:
    id: str
    stage: str
    question: str
    purpose: str


@dataclass(frozen=True)
class Execution:
    case: str
    runs: tuple  # first and last number, "2–4" is three runs
    question: str
    purpose: str
    how: str
    commit: str
    date: str
    result: str
    evidence: str
    problem: str


def cells(line):
    """The cells of a table row, or nothing. An escaped pipe belongs to its cell."""
    if not line.startswith("|"):
        return []
    parts = re.split(r"(?<!\\)\|", line.strip())[1:-1]
    return [part.strip().replace("\\|", "|") for part in parts]


def described(text):
    """Case ID -> scenario and pass condition, from the tables of the cluster acceptance plan."""
    rows = (cells(line) for line in text.splitlines())
    return {row[0]: "：".join(row[1:3]) for row in rows if row and re.fullmatch(r"A[A-Z]-\d+", row[0])}


def expand(cell):
    """`6-3 AC-01 至 AC-13、AC-15` -> its case IDs. A group that names none is a case itself."""
    group, _, rest = cell.partition(" ")
    found = []
    for first, last in re.findall(r"([A-Z]+-\d+)(?:\s*至\s*([A-Z]+-\d+))?", rest):
        prefix, start = first.split("-")
        end = (last or first).split("-")[1]
        found += [f"{prefix}-{number:0{len(start)}d}" for number in range(int(start), int(end) + 1)]
    return found or [group]


def questions(section):
    """Stage number -> the questions it answers. Preparation answers none of the six: 0."""
    rows = (cells(line) for line in section)
    return {row[0]: "0" if row[0] == "0" else row[2] for row in rows if len(row) > 2 and row[0].isdigit()}


def row_cases(row, header, descriptions):
    """The cases one line of a case table defines, with their purpose."""
    if not row or not header or not re.match(rf"{CASE}(?:\s|$)", row[0]):
        return
    # Tables that do not name what a case proves say it in all their columns.
    column = next((i for i, name in enumerate(header) if name in PURPOSE), 0)
    purpose = row[column] if column else " · ".join(row[1:])
    for case in expand(row[0]):
        yield case, descriptions.get(case) or purpose


def plan_cases(plan, groups):
    """Every case of the plan's fifth section, in the order of the plan."""
    section = re.search(r"^## 五、.*?(?=^## 六、|\Z)", plan, re.M | re.S)
    if not section:
        raise ValueError("计划里没有“五、验收阶段”一节")
    lines, descriptions = section[0].splitlines(), described(groups)
    asked, stage, header, found, mentioned = questions(lines), "", [], {}, {}
    for number, line in enumerate(lines):
        if heading := STAGE.match(line):
            stage = f"阶段 {heading[1]}　{heading[2]}"
            question = asked.get(heading[1], "")
        if not stage:
            continue
        row = cells(line)
        if not row:
            header = []
        elif row[0] in ("用例", "用例组"):
            header = row
        item = re.match(rf"- \[.\] \*\*({CASE})\*\*\s*(.*)", line)
        defined = [(item[1], item[2])] if item else row_cases(row, header, descriptions)
        for case, purpose in defined:
            found.setdefault(case, (number, Case(case, stage, question, purpose)))
        for sentence in re.split(r"(?<=。)", line):
            for case in re.findall(rf"（(?:集群方案 )?({CASE})）", sentence):
                mentioned.setdefault(case, (number, Case(case, stage, question, sentence.replace(f"（{case}）", ""))))
    # A case may be defined in running text only: “证明机制可用（D-01）”.
    return {case: value for case, (_, value) in sorted((mentioned | found).items(), key=lambda x: x[1][0])}


def executions(text):
    """The rows under the execution heading, oldest first."""
    rows = []
    for line in record_lines(text):
        row = cells(line)
        if not row or row[0] == COLUMNS[0] or re.fullmatch(r":?-+:?", row[0]):
            continue
        if len(row) != len(COLUMNS):
            raise ValueError(f"台账这一行不是 {len(COLUMNS)} 列：{line[:80]}")
        numbers = [int(n) for n in re.findall(r"\d+", row[1])]
        if not numbers:
            raise ValueError(f"台账这一行没有写第几次：{line[:80]}")
        rows.append(Execution(row[0], (numbers[0], numbers[-1]), *row[2:]))
    return rows


def record_lines(text):
    if SECTION not in text.splitlines():
        raise ValueError(f"台账里没有“{SECTION}”一节")
    return text.split(f"{SECTION}\n", 1)[1].split("\n## ", 1)[0].splitlines()


def appended(text, execution):
    """The ledger with one more row after the last one. Every existing line stays as it is."""
    values = [execution.case, str(execution.runs[0]), *list(vars(execution).values())[2:]]
    line = "| " + " | ".join(" ".join(value.split()).replace("|", "\\|") for value in values) + " |"
    lines = text.splitlines(keepends=True)
    start = next(i for i, x in enumerate(lines) if x.strip() == SECTION)
    end = next((i for i in range(start + 1, len(lines)) if lines[i].startswith("## ")), len(lines))
    last = max((i for i in range(start, end) if lines[i].startswith("|")), default=None)
    if last is None:
        raise ValueError("台账的执行记录没有表头")
    if not lines[last].endswith("\n"):
        lines[last] += "\n"
    return "".join([*lines[:last + 1], line + "\n", *lines[last + 1:]])


def parent(case, known):
    """The case this ID is a part of: P0-07-5 of P0-07."""
    return next((k for k in known if case.startswith(k + "-")), None)


def new_execution(options, cases, rows):
    """The row to append, or a reason why the ledger could not explain it later."""
    case, owner = options.case, cases.get(options.case) or cases.get(parent(options.case, cases))
    earlier = [row for row in rows if row.case == case]
    family = [row for row in rows if row.case.rsplit("-", 1)[0] == case.rsplit("-", 1)[0]]
    if not owner and not family:
        raise ValueError(f"计划里没有用例 {case}")
    if options.result not in RESULTS:
        raise ValueError(f"结果只能是：{'、'.join(RESULTS)}")
    if options.result == "修复后通过" and not any(row.result == "失败" for row in earlier):
        raise ValueError(f"{case} 没有失败记录，不能写“修复后通过”")
    purpose = options.purpose or (earlier[-1].purpose if earlier else cases[case].purpose if case in cases else "")
    for name, value in (("--evidence", options.evidence), ("--how", options.how), ("--purpose", purpose)):
        if not value.strip():
            raise ValueError(f"{name} 不能为空")
    number = max((row.runs[1] for row in earlier), default=0) + 1
    question = options.question or (earlier[-1].question if earlier else (owner or family[-1]).question)
    commit = options.commit or head()
    return Execution(case, (number, number), question, purpose, options.how, f"`{commit.strip('`')}`",
                     options.date, options.result, options.evidence, options.problem)


def head():
    return subprocess.run(["git", "rev-parse", "--short=9", "HEAD"], cwd=ROOT, capture_output=True, text=True,
                          check=True).stdout.strip()


def add(options, cases):
    # Several sessions may record at once, so read, number and write under one lock.
    with options.ledger.open("r+", encoding="utf-8") as file:
        fcntl.flock(file, fcntl.LOCK_EX)
        text = file.read()
        row = new_execution(options, cases, executions(text))
        file.seek(0)
        file.write(appended(text, row))
    print(f"{row.case} 第 {row.runs[0]} 次：{row.result}")
    return 0


def check(options, cases):
    rows = executions(options.ledger.read_text())
    latest = {row.case: row.result for row in rows}
    bad = [f"{row.case} 第 {row.runs[0]} 次的结果“{row.result}”不在取值里" for row in rows if row.result not in RESULTS]
    open_cases = [case for key, case in cases.items() if key not in latest]
    for problem in bad:
        print(problem)
    if open_cases:
        print(f"没有结论的用例 {len(open_cases)} 个：")
    for case in open_cases:
        parts = sorted({row.case for row in rows if parent(row.case, [case.id])})
        note = f"（只有分项记录：{'、'.join(parts)}）" if parts else ""
        print(f"  {case.id} {case.purpose}{note}")
    tally = Counter(latest[case] for case in cases if case in latest)
    print(f"计划共 {len(cases)} 个用例，已有结论 {len(cases) - len(open_cases)} 个："
          + "，".join(f"{result} {tally[result]}" for result in RESULTS if tally[result]))
    if missing := [case for case in described(options.groups.read_text()) if case not in cases]:
        print(f"集群验收方案有、本计划没有列出：{'、'.join(missing)}")
    return 1 if open_cases or bad else 0


def shown(row):
    """The report has no column for how a case ran, so it shows that text where the evidence points to it."""
    return row.how if row.evidence == "见做法" else row.evidence


def detail(case, question, purpose, rows):
    """One case with every one of its runs."""
    count = sum(last - first + 1 for first, last in (row.runs for row in rows))
    numbers = ["–".join(map(str, sorted(set(row.runs)))) for row in rows]
    label = [f"{number} {row.result}" for number, row in zip(numbers, rows)]
    values = [case, question, purpose, str(count), "<br>".join(label) or "没有执行",
              "<br>".join(f"{number}：{shown(row)}" for number, row in zip(numbers, rows)),
              "、".join(dict.fromkeys(row.problem for row in rows if row.problem))]
    return "| " + " | ".join(value.replace("|", "\\|") for value in values) + " |"


def render(options, cases):
    rows = executions(options.ledger.read_text())
    recorded = {}
    for row in rows:
        recorded.setdefault(row.case, []).append(row)
    stages = {}
    for case in cases.values():
        parts = [key for key in recorded if parent(key, [case.id])]
        stages.setdefault(case.stage, []).extend(
            [(case.id, case.question, case.purpose), *((p, recorded[p][0].question, recorded[p][0].purpose) for p in parts)])
    others = [key for key in recorded if key not in cases and not parent(key, cases)]
    if others:
        stages["计划之外的记录"] = [(key, recorded[key][0].question, recorded[key][0].purpose) for key in others]
    for stage, entries in stages.items():
        print(f"### {stage}\n\n| 用例 | 对应问题 | 想证明什么 | 执行次数 | 每次结果 | 依据 | 问题 |\n|---|---:|---|---:|---|---|---|")
        for case, question, purpose in entries:
            print(detail(case, question, purpose, recorded.get(case, [])))
        print()
    return 0


def arguments(values):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest="command", required=True)
    for name, action in (("add", add), ("check", check), ("render", render)):
        command = commands.add_parser(name)
        command.set_defaults(action=action)
        command.add_argument("--plan", type=Path, default=PLAN)
        command.add_argument("--groups", type=Path, default=GROUPS)
        command.add_argument("--ledger", type=Path, default=LEDGER)
        if name == "add":
            command.add_argument("case")
            for option in ("--result", "--how", "--evidence"):
                command.add_argument(option, required=True)
            for option in ("--problem", "--purpose", "--question", "--commit"):
                command.add_argument(option, default="")
            command.add_argument("--date", default=date.today().isoformat(), help="可带起止时间：2026-12-30 14:00–14:20")
    return parser.parse_args(values)


def main(values=None):
    options = arguments(values)
    try:
        return options.action(options, plan_cases(options.plan.read_text(), options.groups.read_text()))
    except ValueError as error:
        raise SystemExit(f"acceptance_ledger: {error}") from error


if __name__ == "__main__":
    sys.exit(main())
