"""Drivers, and requests that change or extend a package an earlier run delivered. No Host, no model."""
import json
import random
import sqlite3
import tempfile
import unittest
from dataclasses import replace
from pathlib import Path
from unittest.mock import patch

from test_acceptance import CLEAN, Isolated, states, step

import acceptance
import followup
import operate
import record
import scenario
import verdict

FIELD, NAMING, ALARM = "equipment_inspection_field", "equipment_inspection_naming", "equipment_inspection_alarm"
SECOND = "equipment_downtime"
LINE = ["--repository", "o/r", "--actor-id", "5", "--skip-ocr-check"]
RESULT = {"business_id": "inspection", "package_digest": "1" * 64}


class Host:
    """Answers what a follow-up asks, and remembers what it was told."""
    epochs = {"onboarding": 3, "software": 4}
    status = "completed"
    # The package was published again after the earlier run; only the last one is active.
    installed = [{"id": "equipment", "digest": "1" * 64, "active": False}, {"id": "equipment", "digest": "2" * 64, "active": True},
                 {"id": "other", "digest": "3" * 64, "active": True}]

    def __init__(self, run=None):
        self.calls = []

    def call(self, method, side=None, **params):
        self.calls.append((method, side, params))
        return {"service.get": {"status": self.status, "result": RESULT}, "query.domain.extension_targets": self.installed,
                "query.domain.active": {"defaults": {"orchestration": {"mode": "agent-auto"}, "role_agent_bindings": {}, "workflow_ref": "w"}},
                "query.workspace": {"active_project": {"id": "p", "revision": 1}}, "service.submit": {"request_id": "new"}}.get(method, {})

    def upload(self, side, name, data, digest):
        return name

    def sent(self, method):
        return [params for name, _, params in self.calls if name == method]


class Prepare(Isolated):
    def first(self, **changes):
        acceptance.main(["prepare", "one", *LINE, "--port", "7"])
        run = scenario.load("one").updated(request_id="first", projects={"software": "s", "onboarding": "o"}, **changes)
        run.data.mkdir(parents=True)
        return run

    def follow(self, name, case, *more, after="one"):
        acceptance.main(["prepare", name, "--case", case, "--after", after, "--skip-ocr-check", *more])
        return scenario.load(name)

    def test_the_driver_is_kept_with_the_run_and_the_managers_plan_is_the_default(self):
        for driver in scenario.DRIVERS:
            acceptance.main(["prepare", driver, *LINE, "--driver", driver])
            self.assertEqual(scenario.load(driver).driver, driver)
        acceptance.main(["prepare", "plain", *LINE])
        self.assertEqual(scenario.load("plain").driver, "agent-auto")

    def test_a_run_recorded_before_drivers_existed_still_loads(self):
        acceptance.main(["prepare", "old", *LINE])
        path = scenario.load("old").home / "run.json"
        kept = {key: value for key, value in json.loads(path.read_text()).items() if key not in ("driver", "previous")}
        path.write_text(json.dumps(kept))
        self.assertEqual((scenario.load("old").driver, scenario.load("old").previous), ("agent-auto", ""))

    def test_a_follow_up_works_on_the_data_projects_and_repository_of_the_earlier_run(self):
        one = self.first(harness="", model="")
        two = self.follow("two", FIELD, "--driver", "manual")
        self.assertEqual((two.data, two.port, two.projects, two.repository, two.actor_id), (one.data, 7, one.projects, "o/r", 5))
        self.assertEqual((two.previous, two.request_id, two.driver, two.harness, two.model), ("first", "", "manual", "", ""))
        self.assertNotEqual(two.home, one.home)
        self.assertEqual(self.follow("own", FIELD, "--harness", "pi", "--model", "m").model, "m")

    def test_a_follow_up_names_a_run_its_case_can_follow(self):
        self.first()
        for line in (["--case", FIELD], ["--case", NAMING, "--after", "one"], ["--after", "one"],
                     ["--case", FIELD, "--after", "one", "--data", "x"], ["--case", FIELD, "--after", "one", "--repository", "o/x"]):
            with self.assertRaises(SystemExit, msg=line):
                acceptance.main(["prepare", "bad", "--skip-ocr-check", *line])
        scenario.load("one").updated(request_id="")
        with self.assertRaisesRegex(SystemExit, "one"):
            self.follow("two", FIELD)

    def test_the_cases_can_be_done_one_after_the_other(self):
        self.first()
        for name, case, after in (("two", FIELD, "one"), ("three", NAMING, "two"), ("four", ALARM, "three"), ("five", SECOND, "four")):
            run = self.follow(name, case, after=after)
            run.updated(request_id=name)
        self.assertEqual(scenario.load("five").previous, "four")


class Submit(Isolated):
    def run_of(self, case, **changes):
        return scenario.Run("r", case, 1, "silent", "o/r", 5, 1, "c", projects={"onboarding": "o", "software": "s"}, **changes)

    def test_a_change_names_the_business_and_the_version_in_use(self):
        sent = followup.request_input(Host(), self.run_of(FIELD, previous="first"), scenario.settings(FIELD))
        self.assertEqual(sent["target"], {"business_id": "inspection", "baseline_ref": "2" * 64})
        self.assertEqual((sent["intent"], sent["previous_request_id"]), ("modify", "first"))
        self.assertEqual(sent["repository_request"], {"mode": "reuse", "repository": "o/r", "private": True})

    def test_another_business_gets_a_name_of_its_own_and_follows_no_request_of_it(self):
        case = scenario.settings(SECOND)
        sent = followup.request_input(Host(), self.run_of(SECOND, previous="first"), case)
        self.assertEqual((sent["intent"], sent["target"]["business_id"]), ("add", case["business"]))
        # The Host refuses an earlier request that delivered another business.
        self.assertNotIn("previous_request_id", sent)

    def test_nothing_is_sent_while_the_earlier_request_is_open_or_its_package_is_off(self):
        run, case = self.run_of(FIELD, previous="first"), scenario.settings(FIELD)
        with patch.object(Host, "status", "running"), self.assertRaisesRegex(SystemExit, "first"):
            followup.request_input(Host(), run, case)
        with patch.object(Host, "installed", Host.installed[:1]), self.assertRaisesRegex(SystemExit, "启用"):
            followup.request_input(Host(), run, case)

    def test_every_request_meets_the_schema_of_the_service(self):
        import jsonschema
        contract = operate.package("domain-onboarding", "services/lifecycle/service.json")
        for path in sorted((scenario.HERE / "cases").glob("*/case.json")):
            case = path.parent.name
            settings, host = scenario.settings(case), Host()
            run = self.run_of(case, previous="first" if settings.get("after") else "")
            run.home.mkdir(parents=True, exist_ok=True)
            (run.home / "inputs").mkdir(exist_ok=True)
            (run.home / "inputs/request.md").write_text("要求")
            for name in settings["files"]:
                (run.home / "inputs" / name).write_bytes(b"x")
            with patch.object(operate, "Client", lambda run, host=host: host):
                operate.submit(run)
            sent, = host.sent("service.submit")
            jsonschema.validate(sent["input"], contract["input_schema"])

    def test_the_driver_is_set_for_the_onboarding_team_only(self):
        for driver in scenario.DRIVERS:
            for side, expected in (("onboarding", driver), ("software", "agent-auto")):
                host = Host()
                operate.configure(host, side, driver=driver)
                sent, = host.sent("project.configuration.update")
                self.assertEqual(sent["payload"]["orchestration"]["mode"], expected, side)

    def test_the_operator_allows_the_package_to_be_extended(self):
        host = Host()
        followup.allow(host, self.run_of(FIELD, previous="first"))
        sent, = host.sent("service.target")
        self.assertEqual((sent["target_domain"], sent["source"], sent["enabled"]), ("equipment", "host", True))


class Cases(unittest.TestCase):
    def test_the_changed_form_has_one_field_more_and_reads_the_rest_as_before(self):
        base, new = scenario.samples_module("equipment_inspection"), scenario.samples_module(FIELD)
        self.assertEqual(new.FIELDS[:-1], base.FIELDS)
        self.assertEqual(scenario.samples_module(NAMING).FIELDS, new.FIELDS)
        text = (scenario.case_path(FIELD) / "request.md").read_text()
        self.assertIn(new.FIELDS[-1][1], text)

    def test_the_computed_column_states_which_vibration_is_over_the_limit(self):
        module = scenario.samples_module(ALARM)
        self.assertEqual([module.alarm(value) for value in ("2.7 mm/s", "2.8 mm/s", "2.9 mm/s")], ["否", "否", "是"])
        for seed in range(50):
            expected = module.expectations(module.sheets(random.Random(seed)))
            for prefix in ("d", "h7", "h8"):
                over = float(expected[f"{prefix}.vibration"].removesuffix("mm/s")) > 2.8
                self.assertEqual(expected[f"{prefix}.vibration_alarm"], "是" if over else "否")
            self.assertNotEqual(expected["h7.vibration_alarm"], expected["h8.vibration_alarm"])

    def test_the_second_business_states_how_long_each_stop_lasted(self):
        module = scenario.samples_module(SECOND)
        for seed in range(200):
            for name, sheet in module.sheets(random.Random(seed)).items():
                (stop, restart), minutes = (sheet["values"][key] for key in ("stop_time", "restart_time")), sheet["minutes"]
                hours = [int(value[:2]) * 60 + int(value[3:]) for value in (stop, restart)]
                self.assertEqual(hours[1] - hours[0], minutes, name)
                self.assertGreater(minutes, 0)
                self.assertLess(hours[1], 24 * 60)

    def test_what_a_case_calls_its_business_never_reaches_shared_guidance(self):
        terms = {term.lower() for term in json.loads((scenario.ROOT / "tests/fixtures/acceptance-sample-terms.json").read_text())["terms"]}
        self.assertTrue({"lube_level", "停机单", "restart_time"} <= terms)


def operator(command, side="onboarding", at=5):
    return {"at": at, "kind": "operator", "side": side, "command": command, "target": "x"}


class Judged(unittest.TestCase):
    def test_an_operator_who_drives_by_hand_is_no_intervention(self):
        work = [*CLEAN, operator("workflow.step.dispatch", at=1), operator("workflow.step.accept", at=2), operator("workflow.step.confirm", at=3)]
        self.assertEqual(states(work, driver="manual")["1"], "met")
        for driver in ("agent-workflow", "agent-auto", "rust"):
            self.assertEqual(states(work, driver=driver)["1"], "missed", driver)
        self.assertEqual(states([*work, operator("workflow.step.retry")], driver="manual")["1"], "missed")

    def test_a_driver_without_a_manager_leaves_the_decisions_to_people(self):
        asked = {"at": 4, "kind": "request", "id": "r", "status": "running", "needs_person": True}
        work = [*CLEAN[:-1], asked, operator("workflow.step.confirm"), CLEAN[-1]]
        for driver, state in (("manual", "met"), ("rust", "met"), ("agent-workflow", "missed"), ("agent-auto", "missed")):
            found = states(work, driver=driver)
            self.assertEqual((found["1"], found["4"]), (state, state), driver)

    def test_the_delegated_team_keeps_its_own_manager(self):
        merge = [*CLEAN, operator("workflow.step.confirm", side="software")]
        self.assertEqual([states(merge, driver=d)["1"] for d in ("rust", "agent-auto")], ["met", "missed"])
        self.assertEqual(states([*CLEAN, operator("workflow.step.dispatch", side="software")], driver="manual")["1"], "missed")

    def test_a_run_that_was_not_driven_as_asked_does_not_pass(self):
        def driven(*modes):
            return [*CLEAN, *({"at": n, "kind": "driver", "side": "onboarding", "id": "w", "mode": mode, "epoch": n} for n, mode in enumerate(modes, 1))]
        self.assertTrue(verdict.judge(driven("rust"), driver="rust")["passed"])
        result = verdict.judge(driven("agent-auto"), driver="rust")
        self.assertFalse(result["passed"])
        self.assertIn("agent-auto", verdict.report(result, CLEAN))
        # Another driver may take over; the one the run is about has to be the first.
        self.assertEqual(verdict.judge(driven("rust", "rust", "manual"), driver="rust")["drivers"], ["rust", "manual"])
        self.assertTrue(verdict.judge(CLEAN)["passed"], "an earlier recording does not say who drove")


class Recorded(unittest.TestCase):
    def store(self, home, rows):
        place = Path(home, "d/projects/p")
        place.mkdir(parents=True)
        db = sqlite3.connect(place / "project.sqlite3")
        db.execute("create table governance_records(id,type,data)")
        db.executemany("insert into governance_records values(?,?,?)", [(key, kind, json.dumps(data)) for key, kind, data in rows])
        db.commit()
        db.close()
        return record.Store(Path(home), "d", "p")

    def test_the_workflow_of_a_request_is_found_without_a_manager(self):
        with tempfile.TemporaryDirectory() as home:
            store = self.store(home, [
                ("w", "workflow_instance", {"owner_id": "q", "root_instance_id": "w"}),
                ("child", "workflow_instance", {"owner_id": "q", "root_instance_id": "w"}),
                ("other", "workflow_instance", {"owner_id": "earlier", "root_instance_id": "other"}),
                ("workflow-driver:w", "workflow_driver", {"mode": "manual", "epoch": 2})])
            self.assertEqual(store.root("q"), "w")
            self.assertIsNone(store.root("unknown"))
            self.assertEqual(store.driver("w"), {"mode": "manual", "epoch": 2})
            self.assertEqual(store.driver("other"), {"mode": "manual", "epoch": 0}, "one started by hand has no record")
            self.assertIsNone(store.driver("packed"))

    def test_the_delegations_of_an_earlier_request_are_not_recorded_again(self):
        def ticket(name, owner):
            return {"key": f"out:{name}", "value": {"id": name, "owner": owner, "status": "completed", "request": {"revision": 1}}}
        rows = [ticket("old", "first"), ticket("new", "q"), {"key": "root:x", "value": {}}]
        self.assertEqual([found["id"] for found in record.tickets(rows, "q")], ["new"])

    def test_steps_are_recorded_when_nobody_but_the_operator_drives(self):
        class Client:
            def call(self, method, side=None, **params):
                return {"service.get": {"status": "running"}, "query.orchestration": {}, "query.workflow_delegation": {"items": []},
                        "query.workflow_instance": {"runtime": {"steps": [{**step("interview"), "id": "e", "started": 1, "finished": 2}]}}}[method]
        with tempfile.TemporaryDirectory() as home, patch.object(scenario, "RUNS", Path(home)), \
                patch.object(record, "listener", return_value=1), patch("builtins.print"):
            run = scenario.Run("r", "equipment_inspection", 1, "silent", "o/r", 1, 1, "c", request_id="q", driver="manual",
                               projects={"onboarding": "p", "software": "s"})
            run.home.mkdir()

            class Store:
                def root(self, owner):
                    return "w" if owner == "q" else None

                def driver(self, root):
                    return {"mode": "manual", "epoch": 1}

                def receipts(self, since):
                    return []
                refusals = operator_commands = receipts
            recorder = record.Recorder(run)
            recorder.stores = {"onboarding": Store(), "software": Store()}
            recorder.poll(Client())
            kinds = [json.loads(line)["kind"] for line in run.record.read_text().splitlines()]
        self.assertIn("step", kinds)
        self.assertIn("driver", kinds)


if __name__ == "__main__":
    unittest.main()
