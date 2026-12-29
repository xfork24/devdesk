"""The acceptance ledger only ever grows, and check names every case that has no conclusion."""
import contextlib
import io
import tempfile
import unittest
from pathlib import Path

import acceptance_ledger as ledger

PLAN = """# 计划

## 四、疑点

| 编号 | 疑点 |
|---|---|
| Q1 | 不是用例 |

## 五、验收阶段

| 阶段 | 内容 | 对应你的问题 | 依赖 |
|---|---|---|---|
| 0 | 预检 | 全部 | 无 |
| 1 | L0 | 1 | 0 |
| 4 | 接入 | 3 | 1 |
| 6 | 集群 | 5 | 0，6-3 依赖 O-01 |

### 阶段 0　预检

- [ ] **P0-01** 记录候选提交

### 阶段 1　L0 核心

| 用例 | 想证明什么 | 做法 | 通过条件 |
|---|---|---|---|
| L0-01 | 每条记录都合法 | `check-defaults.sh` | 没有悬空引用 |

### 阶段 4　接入

替身覆盖四种方式，证明机制可用（D-01）。依赖 L0-01。

| 用例 | 包 | 方式 | 真实任务 |
|---|---|---|---|
| D-02 | 软件开发 | `manual` | 一个小 Feature |

### 阶段 6　集群

| 用例组 | 想证明什么 | 主要入口 | 通过条件 |
|---|---|---|---|
| 6-1 AK-01 至 AK-02 | 两端相同 | `runtime_parity.py` | 一致 |
| 6-2 重试 | 该重试的重试 | `failures` | 自动恢复 |
| 6-3 AC-01、AC-03 | 只有一个结果 | `runtime_capacity.py` | 一个终态 |

## 六、性能目标

| 用例 | 不在这一节 |
|---|---|
| ZZ-01 | 不是用例 |
"""
GROUPS = """| 编号 | 场景与注入 | 通过条件 |
|---|---|---|
| AK-01 | 正常完成 | 轨迹一致 |
| AK-02 | 业务拒绝 | 原因一致 |
| AC-01 | 100 个键 | I1 成立 |
| AC-02 | 4 个 Runtime | I2 成立 |
| AC-03 | 进程暂停 | 提交为零 |
"""
LEDGER = """# 台账

## 执行记录

| 用例 | 次 | 对应问题 | 想证明什么 | 做法 | 提交 | 日期 | 结果 | 依据 | 问题 |
|---|---:|---:|---|---|---|---|---|---|---|
| P0-预检-1 | 1 | 0 | 令牌可用 | 读取权限 | `ce5b70814` | 2026-12-30 | 通过 | 有权限 | |
| P0-01-5 | 1 | 1 | 能对话 | 真实会话 | `ce5b70814` | 2026-12-30 | 失败 | 没有事件 | 推断 |
| P0-01-5 | 2–4 | 1 | 能对话 | 重跑三次 | `ce5b70814` | 2026-12-30 | 通过 | 三次通过 | |

## 问题

| 编号 | 状态 |
|---|---|
| Q1 | 待查 |
"""


class Ledger(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.home = Path(folder.name)
        for name, text in (("PLAN.md", PLAN), ("GROUPS.md", GROUPS), ("LEDGER.md", LEDGER)):
            (self.home / name).write_text(text)
        self.path = self.home / "LEDGER.md"

    def run_tool(self, command, *options):
        out, err = io.StringIO(), io.StringIO()
        files = ["--plan", self.home / "PLAN.md", "--groups", self.home / "GROUPS.md", "--ledger", self.path]
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            try:
                code = ledger.main([command, *map(str, files), *options])
            except SystemExit as stopped:
                code = stopped.code
        return code, out.getvalue() + err.getvalue()

    def add(self, case, result="通过", *options):
        return self.run_tool("add", case, "--result", result, "--how", "`run.sh`", "--evidence", "日志",
                             "--commit", "abc123", *options)

    def test_cases_come_from_the_plan_and_groups_expand(self):
        cases = ledger.plan_cases(PLAN, GROUPS)
        self.assertEqual(list(cases), ["P0-01", "L0-01", "D-01", "D-02", "AK-01", "AK-02", "6-2", "AC-01", "AC-03"])
        self.assertEqual(cases["L0-01"].question, "1")
        self.assertEqual(cases["P0-01"].question, "0")
        self.assertEqual(cases["AK-02"].purpose, "业务拒绝：原因一致")
        self.assertEqual(cases["AC-03"].question, "5")
        self.assertIn("机制可用", cases["D-01"].purpose)
        self.assertEqual(cases["D-02"].purpose, "软件开发 · `manual` · 一个小 Feature")

    def test_the_real_plan_and_ledger_parse(self):
        cases = ledger.plan_cases(ledger.PLAN.read_text(), ledger.GROUPS.read_text())
        for case in ("P0-03", "L0-13", "L1-08", "G-07", "O-06", "D-01", "D-09", "F-04", "R-07", "AK-14", "AT-28",
                     "AC-16", "AH-18", "6-5", "6-10", "V-06", "W-07", "Z-10"):
            self.assertIn(case, cases)
        self.assertNotIn("6-1", cases)
        rows = ledger.executions(ledger.LEDGER.read_text())
        self.assertTrue(all(row.result in ledger.RESULTS for row in rows))
        self.assertEqual([r.runs for r in rows if r.case == "P0-07-5"][:2], [(1, 1), (2, 4)])

    def test_check_lists_cases_without_a_conclusion(self):
        code, text = self.run_tool("check")
        self.assertEqual(code, 1)
        self.assertIn("L0-01", text)
        # Its parts were run, the case itself still has no conclusion.
        self.assertRegex(text, r"P0-01 .*P0-01-5")
        # The test plan names it and no group of this plan does.
        self.assertIn("AC-02", text)

    def test_check_passes_once_every_case_has_a_conclusion(self):
        for case in ledger.plan_cases(PLAN, GROUPS):
            self.assertEqual(self.add(case, "未验证")[0], 0)
        code, text = self.run_tool("check")
        self.assertEqual(code, 0)
        self.assertIn("未验证 9", text)

    def test_a_rerun_takes_the_next_number_and_keeps_old_rows(self):
        before = self.path.read_text().splitlines()
        self.add("P0-01-5", "失败")
        self.add("P0-01-5", "修复后通过")
        after = self.path.read_text().splitlines()
        self.assertEqual([line for line in after if line in before], before)
        rows = [r for r in ledger.executions(self.path.read_text()) if r.case == "P0-01-5"]
        self.assertEqual([r.runs for r in rows], [(1, 1), (2, 4), (5, 5), (6, 6)])
        self.assertLess(after.index(next(x for x in after if "| 6 |" in x)), after.index("## 问题"))

    def test_add_fills_in_the_plan_and_keeps_pipes_inside_one_cell(self):
        self.add("L0-01", "通过", "--problem", "a | b\nc")
        row = ledger.executions(self.path.read_text())[-1]
        self.assertEqual((row.question, row.purpose, row.commit), ("1", "每条记录都合法", "`abc123`"))
        self.assertEqual(row.problem, "a | b c")

    def test_add_refuses_what_the_ledger_could_not_explain(self):
        before = self.path.read_text()
        for case, result in (("X-99", "通过"), ("L0-01", "很好"), ("L0-01", "修复后通过")):
            code, _ = self.add(case, result)
            self.assertNotEqual(code, 0, (case, result))
        self.assertNotEqual(self.add("L0-01", "通过", "--evidence", " ")[0], 0)
        self.assertEqual(self.path.read_text(), before)

    def test_parts_of_a_case_and_of_a_recorded_family_may_be_added(self):
        self.assertEqual(self.add("L0-01-2", "通过", "--purpose", "引用闭合")[0], 0)
        self.assertEqual(self.add("P0-预检-2", "通过", "--purpose", "能推送")[0], 0)
        # A part the plan does not describe needs its own purpose.
        self.assertNotEqual(self.add("P0-预检-3")[0], 0)

    def test_check_names_a_row_it_cannot_accept(self):
        self.path.write_text(self.path.read_text().replace("| 失败 | 没有事件", "| 差不多 | 没有事件"))
        code, text = self.run_tool("check")
        self.assertEqual(code, 1)
        self.assertIn("差不多", text)

    def test_render_shows_every_run_of_every_case(self):
        self.add("L0-01", "失败", "--evidence", "首次日志")
        self.add("L0-01", "修复后通过", "--evidence", "再次日志")
        code, text = self.run_tool("render")
        self.assertEqual(code, 0)
        line = next(x for x in text.splitlines() if x.startswith("| L0-01 |"))
        for part in ("首次日志", "再次日志", "1 失败", "2 修复后通过", "| 2 |"):
            self.assertIn(part, line)
        self.assertIn("| P0-01-5 | 1 | 能对话 | 4 |", text)
        self.assertRegex(text, r"\| D-02 \|.*没有执行")


if __name__ == "__main__":
    unittest.main()
