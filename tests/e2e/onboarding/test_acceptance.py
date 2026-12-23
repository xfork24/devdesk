"""The acceptance tool stays idle without its commands and judges recordings correctly. No Host, no model."""
import json
import random
import sqlite3
import sys
import tempfile
import unittest
from dataclasses import replace
from pathlib import Path
from unittest.mock import patch

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import acceptance  # noqa: E402
import operate  # noqa: E402
import record  # noqa: E402
import scenario  # noqa: E402
import verdict  # noqa: E402

CASES = sorted(path.parent.name for path in (HERE / "cases").glob("*/case.json"))


def step(name="build", sequence=1, status="completed", side="onboarding", limited=False):
    return {"at": sequence, "kind": "step", "side": side, "execution": f"{side}/{name}/{sequence}", "step": name, "round": 1,
            "sequence": sequence, "status": status, "limited": limited, "started": sequence}


CLEAN = [{"at": 0, "kind": "host", "id": "host", "pid": 7}, step("interview"), step("build"),
         {"at": 9, "kind": "request", "id": "r", "status": "completed", "needs_person": False}]


def states(recording, **options):
    return {key: item["state"] for key, item in verdict.judge(recording, **options)["standards"].items()}


class Cases(unittest.TestCase):
    def test_every_case_states_what_its_own_samples_read(self):
        for case in CASES:
            module = scenario.samples_module(case)
            sheets = module.sheets(random.Random(1))
            text = scenario.render((scenario.case_path(case) / "request.md").read_text(), module.expectations(sheets))
            self.assertNotIn("{{", text)
            self.assertEqual(sorted(sheets), sorted(scenario.settings(case)["files"]))
            for value in module.expectations(sheets).values():
                self.assertIn(value, text)

    def test_two_runs_never_share_their_hold_out_answers(self):
        module = scenario.samples_module(CASES[0])
        self.assertNotEqual(module.expectations(module.sheets(random.Random(1))), module.expectations(module.sheets(random.Random(2))))

    def test_a_template_cannot_name_a_value_the_samples_lack(self):
        with self.assertRaisesRegex(ValueError, "h9.x"):
            scenario.render("{{h9.x}}", {})

    def test_setup_prepares_every_harness_of_the_factory_bindings(self):
        self.assertTrue({"pi", "dsh", "zcode", "opencode"} <= set(operate.harnesses()))
        self.assertEqual(operate.entry_type()[1], operate.package("software-development", "catalog/defaults.json")["workflow_ref"])

    def test_prepare_starts_nothing(self):
        with tempfile.TemporaryDirectory() as home, patch.object(scenario, "RUNS", Path(home)), \
                patch("urllib.request.build_opener", side_effect=AssertionError("contacted a Host")), \
                patch.object(scenario, "materials", return_value=(scenario.settings(CASES[0])["files"], "")) as drawn:
            drawn.side_effect = lambda case, seed, target: (target.mkdir(parents=True, exist_ok=True), (scenario.settings(case)["files"], ""))[1]
            with patch.object(acceptance.legibility, "misread", side_effect=[["a/x"], []]):
                self.assertEqual(acceptance.main(["prepare", "one", "--repository", "o/r", "--actor-id", "5", "--port", "1"]), 0)
            self.assertEqual(drawn.call_count, 2, "a set the engine cannot read is replaced")
            self.assertEqual(scenario.load("one").approval_mode, "silent")
            self.assertRaises(SystemExit, acceptance.main, ["prepare", "one", "--repository", "o/r", "--actor-id", "5"])


class Verdict(unittest.TestCase):
    def test_an_undisturbed_run_passes_and_claims_nothing_about_quota(self):
        self.assertEqual(states(CLEAN), {"1": "met", "2": "met", "3": "met", "4": "met", "5": "untested"})
        self.assertTrue(verdict.judge(CLEAN)["passed"])

    def test_one_operator_command_ends_autonomy(self):
        row = {"at": 5, "kind": "operator", "side": "onboarding", "command": "workflow.step.retry", "target": "x"}
        self.assertEqual(states([*CLEAN, row])["1"], "missed")

    def test_a_decision_is_expected_from_people_in_an_interactive_run_only(self):
        row = {"at": 5, "kind": "operator", "side": "onboarding", "command": "workflow.step.confirm", "target": "x"}
        self.assertEqual(states([*CLEAN, row], mode="interactive")["1"], "met")
        self.assertEqual(states([*CLEAN, row], mode="silent")["1"], "missed")

    def test_only_the_planned_redeployment_is_free(self):
        row = {"at": 5, "kind": "host", "id": "host", "pid": 8}
        self.assertEqual(states([*CLEAN, row])["1"], "missed")
        self.assertEqual(states([*CLEAN, row], planned_restarts=1)["1"], "met")

    def test_a_second_build_misses_both_the_one_check_and_the_first_time_rule(self):
        found = states([*CLEAN, step("build", 2)])
        self.assertEqual((found["2"], found["3"]), ("missed", "missed"))

    def test_a_recorder_that_came_late_still_sees_an_earlier_round(self):
        self.assertEqual(states([*CLEAN[:-1], {**step("review"), "round": 2}, CLEAN[-1]])["3"], "missed")

    def test_the_silent_authorization_is_part_of_the_submission(self):
        row = {"at": 5, "kind": "operator", "side": "onboarding", "command": "workflow.approval.grant", "target": "x"}
        self.assertEqual(states([*CLEAN, row])["1"], "met")

    def test_quota_is_met_only_when_the_waiting_step_finished_by_itself(self):
        waited = [*CLEAN, step("review", status="running", limited=True)]
        self.assertEqual(states(waited)["5"], "missed")
        self.assertEqual(states([*waited, step("review")])["5"], "met")

    def test_an_unfinished_run_never_passes(self):
        self.assertFalse(verdict.judge(CLEAN[:-1])["passed"])

    def test_the_first_silent_run_is_judged_as_its_report_says(self):
        recording = verdict.rows(acceptance.BASELINE)
        result = verdict.judge(recording)
        self.assertEqual({key: item["state"] for key, item in result["standards"].items()}, dict.fromkeys("12345", "missed"))
        self.assertEqual((result["finished"], result["autonomous"], result["unplanned_restarts"], result["refusals"]), (True, False, 12, 56))
        self.assertIn("| 被拒绝的请求 | 56 | 56 |", verdict.report(result, recording, result))


class Recording(unittest.TestCase):
    def test_a_refusal_keeps_its_code_and_never_the_arguments(self):
        text = json.dumps({"toolName": "t", "isError": False, "args": {"code": "secret", "message": "secret"},
                           "result": {"content": [{"text": json.dumps({"code": "invalid_params", "message": "缺少 plan"})}]}})
        self.assertTrue(record.refused(text))
        self.assertEqual(record.reason(text), {"tool": "t", "code": "invalid_params", "message": "缺少 plan"})
        self.assertFalse(record.refused(json.dumps({"toolName": "t", "result": {"content": [{"text": "ok"}]}})))

    def test_operator_commands_are_read_from_the_project_and_the_managers_are_not(self):
        with tempfile.TemporaryDirectory() as home:
            place = Path(home, "d/projects/p")
            place.mkdir(parents=True)
            db = sqlite3.connect(place / "project.sqlite3")
            db.execute("create table events(id integer primary key,target,kind,detail,time)")
            db.executemany("insert into events(target,kind,detail,time) values(?,?,?,?)", [
                ("a", "workflow.step.retry", '{"actor":{"kind":"human"}}', 20), ("b", "service.bind", '{"actor":{"kind":"human"}}', 5),
                ("c", "workflow.step.retry", '{"actor":{"kind":"controller"}}', 30)])
            db.commit()
            db.close()
            found = list(record.Store(Path(home), "d", "p").operator_commands(10))
        self.assertEqual([row["target"] for row in found], ["a"])

    def test_the_same_state_is_written_once(self):
        with tempfile.TemporaryDirectory() as home, patch.object(scenario, "RUNS", Path(home)), patch("builtins.print"):
            run = scenario.Run("r", CASES[0], 1, "silent", "o/r", 1, 1, "c")
            run.home.mkdir()
            recorder = record.Recorder(run)
            for _ in range(2):
                recorder.write(step())
            record.Recorder(replace(run)).write(step())
            self.assertEqual(len(run.record.read_text().splitlines()), 1)


if __name__ == "__main__":
    unittest.main()
