"""The acceptance tool stays idle without its commands and judges recordings correctly. No Host, no model."""
import json
import random
import sqlite3
import sys
import tempfile
import unittest
from dataclasses import replace
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import acceptance  # noqa: E402
import host  # noqa: E402
import operate  # noqa: E402
import publisher  # noqa: E402
import record  # noqa: E402
import relocate  # noqa: E402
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


def drawn(case, seed, target):
    """Samples without drawing them."""
    target.mkdir(parents=True, exist_ok=True)
    return scenario.settings(case)["files"], ""


class Isolated(unittest.TestCase):
    """Runs and the ledger of used repositories live in a folder of the test."""

    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name).resolve()
        for patched in (patch.object(scenario, "RUNS", self.folder / "runs"), patch.object(acceptance, "RUNS", self.folder / "runs"),
                        patch.object(publisher, "LEDGER", self.folder / "keys/repositories.json"),
                        patch.object(scenario, "materials", side_effect=drawn)):
            patched.start()
            self.addCleanup(patched.stop)


class Cases(Isolated):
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
        needed = set()
        for name in operate.DOMAINS.values():
            records = operate.defaults.catalog(name)
            for agent in operate.package(name, "catalog/defaults.json")["role_agent_bindings"].values():
                if agent in records:
                    needed.add(records[records[agent]["capability_ref"]]["harness_ref"].split("-harness-")[1].split("-")[0])
        self.assertTrue(needed)
        self.assertTrue(needed <= set(operate.harnesses()), needed)
        self.assertEqual(operate.entry_type()[1], operate.package("software-development", "catalog/defaults.json")["workflow_ref"])

    def test_setup_enables_only_the_package_a_data_set_lacks(self):
        class Host:
            def __init__(self, active):
                self.active, self.calls = active, []

            def call(self, method, **params):
                self.calls.append(method)
                return {"query.domain.active": {"active": self.active, "epoch": 1}, "domain.review": {"review_digest": "r"},
                        "domain.install": {"digest": "d"}}.get(method, {})
        with tempfile.TemporaryDirectory() as built, patch.object(operate, "BUILT", Path(built)):
            Path(built, "software-development.zip").write_bytes(b"zip")
            new, enabled = Host(None), Host({"id": "software-development"})
            operate.enable(new, "software")
            operate.enable(enabled, "software")
        self.assertEqual([name for name in new.calls if name.startswith("domain.")], ["domain.review", "domain.install", "domain.activate"])
        self.assertEqual(enabled.calls, ["query.domain.active"])

    def test_the_preflight_waits_for_the_receipt_the_host_still_writes(self):
        class Host:
            epochs, replies = {"onboarding": 1}, [None, {"receipt": {"items": [{"status": "missing", "title": "签名", "detail": "x"}]}}]

            def __init__(self, run):
                pass

            def call(self, method, side, **params):
                return self.replies.pop(0)
        with patch.object(operate, "Client", Host), patch("time.sleep"), patch("builtins.print") as said:
            operate.preflight(scenario.Run("r", CASES[0], 1, "silent", "o/r", 1, 1, "c", request_id="q"))
        self.assertIn("missing  签名", said.call_args_list[0].args[0])

    def test_one_harness_for_every_role_changes_nothing_else(self):
        for side, name in operate.DOMAINS.items():
            shipped = operate.package(name, "catalog/defaults.json")["role_agent_bindings"]
            records = operate.defaults.catalog(name)
            # Only the Codex Harness runs the factory model, so this starts from one several run.
            shipped = operate.bindings(name, shipped, "pi", "glm-5-3-flash")
            bound = operate.bindings(name, shipped, "dsh")
            self.assertEqual(bound.keys(), shipped.keys())
            for role, agent in bound.items():
                if agent not in records or role not in operate.newest(shipped):
                    continue
                before, after = (records[records[item]["capability_ref"]] for item in (shipped[role], agent))
                self.assertIn("harness-dsh-", after["harness_ref"])
                self.assertEqual((sorted(after["skills"]), after["model_ref"]), (sorted(before["skills"]), before["model_ref"]), role)
            self.assertEqual(operate.bindings(name, shipped), shipped, side)
        self.assertEqual(operate.harnesses("pi"), ["pi"])

    def test_another_model_keeps_the_duties_of_every_role(self):
        for name in operate.DOMAINS.values():
            shipped = operate.package(name, "catalog/defaults.json")["role_agent_bindings"]
            records = operate.defaults.catalog(name)
            for role, agent in operate.bindings(name, shipped, "pi", "glm-5-3-flash").items():
                if agent in records and role in operate.newest(shipped):
                    self.assertTrue(records[records[agent]["capability_ref"]]["model_ref"].startswith("builtin-model-glm-5-3-flash:"), role)
            with self.assertRaisesRegex(SystemExit, "no-such-model"):
                operate.bindings(name, shipped, "pi", "no-such-model")

    def test_prepare_starts_nothing(self):
        with patch("urllib.request.build_opener", side_effect=AssertionError("contacted a Host")), \
                patch.object(acceptance.legibility, "misread", side_effect=[["a/x"], []]):
            line = ["prepare", "one", "--repository", "o/r", "--actor-id", "5", "--port", "1"]
            self.assertEqual(acceptance.main(line), 0)
            self.assertEqual(scenario.materials.call_count, 2, "a set the engine cannot read is replaced")
            self.assertEqual(scenario.load("one").approval_mode, "silent")
            self.assertRaises(SystemExit, acceptance.main, line)

    def test_a_run_needs_only_its_name(self):
        with patch.object(publisher, "owner", return_value="me"), patch.object(publisher, "account_id", return_value=5):
            for name in ("one", "two"):
                acceptance.main(["prepare", name, "--skip-ocr-check"])
            acceptance.main(["prepare", "three", "--skip-ocr-check", "--harness", "factory", "--model", "factory"])
            self.assertRaises(SystemExit, acceptance.main, ["prepare", "four", "--skip-ocr-check", "--harness", "factory"])
        one, two, three = map(scenario.load, ("one", "two", "three"))
        self.assertEqual((one.harness, one.model, one.repository, one.actor_id), ("pi", "glm-5-3-flash", "me/equipment-inspection1", 5))
        self.assertEqual(one.data, self.folder / "runs/one/data")
        self.assertEqual(two.repository, "me/equipment-inspection2")
        self.assertEqual((three.harness, three.model), ("", ""))

    def test_a_repository_name_is_never_used_twice_even_when_its_run_is_gone(self):
        for name in ("me/thing", "me/thing-2", "me/thing7", "me/thing-else", "you/thing9"):
            publisher.reserve(name)
        self.assertEqual(publisher.next_repository("thing", "me"), "me/thing8")

    def test_a_run_may_use_a_data_folder_of_its_own_choice_that_does_not_exist_yet(self):
        data = self.folder / "data"
        line = ["--repository", "o/r", "--actor-id", "5", "--skip-ocr-check", "--data", str(data)]
        self.assertEqual(acceptance.main(["prepare", "one", *line]), 0)
        self.assertEqual(scenario.load("one").data, data)
        data.mkdir()
        Path(data, "kept").write_text("x")
        self.assertRaises(SystemExit, acceptance.main, ["prepare", "two", *line])
        with patch.object(host, "listener", return_value=None), patch.object(acceptance.relocate, "relocate"):
            acceptance.main(["save", "one", "point"])
            acceptance.main(["restore", "point", "three"])
        self.assertEqual(Path(scenario.load("three").data, "kept").read_text(), "x")
        self.assertNotEqual(scenario.load("three").data, data)

    def test_edits_to_the_checkout_reach_a_run_at_the_next_start_only(self):
        with tempfile.TemporaryDirectory() as folder, patch.object(scenario, "RUNS", Path(folder, "runs")):
            source = Path(folder, "checkout")
            for name in host.FROZEN:
                (source / name).mkdir(parents=True)
                (source / name / "a").write_text("before")
            run = scenario.Run("r", CASES[0], 1, "silent", "o/r", 1, 1, "c")
            frozen = host.freeze(run, source)
            parent = run.toolchains.stat().st_ino
            (source / "sdk/a").write_text("after")
            self.assertEqual((frozen / "sdk/a").read_text(), "before")
            again = host.freeze(run, source)
            self.assertEqual((again / "sdk/a").read_text(), "after")
            self.assertNotEqual(again, frozen)
            self.assertEqual([again], list(run.toolchains.iterdir()))
            self.assertEqual(parent, run.toolchains.stat().st_ino)


class Publication(unittest.TestCase):
    def test_a_host_keeps_the_targets_of_its_other_repositories(self):
        other = {"repository": "me/source", "branch": "main", "actor_id": 7, "policy": {"mode": "local_unprotected"}}
        first = scenario.publication_policy("me/orders", 7, {"targets": [other]})
        again = scenario.publication_policy("me/orders", 7, first)
        self.assertEqual(again, first)
        self.assertEqual([(t["repository"], t["branch"]) for t in again["targets"]],
                         [("me/source", "main"), ("me/orders", "main"), ("me/orders", "devdesk/features/*")])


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

    def test_what_the_platform_does_in_the_submitters_name_is_no_intervention(self):
        def command(at, name="workflow.start", target="r", **by):
            return {"at": at, "kind": "operator", "side": "onboarding", "command": name, "target": target, **by}
        own = {"by": "platform"}
        self.assertEqual(states([*CLEAN, command(1, **own), command(2, "repository.connect", "p", **own)])["1"], "met")
        self.assertEqual(states([*CLEAN, command(1), command(1, **own)])["1"], "met")
        self.assertEqual(states([*CLEAN, command(1, **own), command(5, **own)])["1"], "missed")
        self.assertEqual(states([*CLEAN, command(1)])["1"], "missed")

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
    def test_sidecar_matches_finished_calls_once_per_session_and_turn(self):
        start = dict(project="p", session="s", turn="t", call="1", state="started")
        refused = dict(start, state="refused")
        rows = [refused, start, refused, dict(start, session="different"), dict(start, turn="other"),
                dict(start, background=True), dict(start, background=True, state="finished")]
        counts = record.receipt_counts(rows * 2)
        self.assertEqual(counts["business"], dict(completed=0, refused=1, unmatched=2))
        self.assertEqual(counts["diagnosis"], dict(completed=1, refused=0, unmatched=0))

    def test_sidecar_restores_the_decision_owner_without_copying_arguments(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            project = root / "domain/projects/p"
            project.mkdir(parents=True)
            db = sqlite3.connect(project / "project.sqlite3")
            db.executescript("""
                create table governance_records(id,type,data);
                create table turns(id,started,client_message_id);
                create table conversation_events(id,turn_id,session_id,kind,content,time);
                create table events(id,target,kind,detail,time);
                insert into turns values ('turn',21,null);
            """)
            raw = json.dumps(dict(execution_id="step", expected_revision=7, reason="never copy this"))
            digest = record.hashlib.sha256(raw.encode()).hexdigest()
            path = project / "payloads/objects" / digest[:2] / digest[2:4] / digest
            path.parent.mkdir(parents=True)
            path.write_text(raw)
            call = dict(method="workflow.decision.accept", session_id="s", call_id="c", turn_id="turn",
                        status="succeeded", arguments={"$devdesk_project_payload_v1": dict(sha256=digest)},
                        receipt=dict(acceptance_owner="segment", next_action="wait_for_segment"))
            db.execute("insert into governance_records values ('event','controller_tool_call',?)", (json.dumps(call),))
            db.commit()
            db.close()
            store = record.Store(root, "domain", "p")
            self.addCleanup(store.db.close)
            self.assertEqual(list(store.receipts(22)), [])
            row, = store.receipts(21)
            self.assertEqual((row["owner"], row["expected_revision"], row["execution"]), ("segment", 7, "step"))
            self.assertNotIn("never copy", json.dumps(row))
            path.write_text("{}")
            self.assertEqual(next(store.receipts(21))["state"], "evidence_incomplete")

    def test_a_refusal_keeps_its_code_and_never_the_arguments(self):
        text = json.dumps({"toolName": "t", "isError": False, "args": {"code": "secret", "message": "secret"},
                           "result": {"content": [{"text": json.dumps({"code": "invalid_params", "message": "缺少 plan"})}]}})
        self.assertTrue(record.refused(text))
        self.assertEqual(record.reason(text), {"tool": "t", "code": "invalid_params", "message": "缺少 plan"})
        self.assertFalse(record.refused(json.dumps({"toolName": "t", "result": {"content": [{"text": "ok"}]}})))
        accepted = {"accepted": True, "execution": {"failure": {"code": "blocked", "message": "上一轮的失败"}}}
        self.assertFalse(record.refused(json.dumps({"toolName": "t", "result": {"content": [{"text": json.dumps(accepted)}]}})))

    def test_a_check_that_names_what_a_draft_still_lacks_is_no_refusal(self):
        found = {"code": "schema_validation", "message": "缺少必填字段 contract"}
        unfinished = {"structure_valid": False, "checks": [{"key": "domain_preflight_1", "status": "failed"}],
                      "format_schema_error": found}
        for body, refused in ((unfinished, False), (found, True)):
            text = json.dumps({"toolName": "devdesk_spec_lint", "isError": False,
                               "result": {"content": [{"text": json.dumps(body)}], "details": {"success": not refused}}})
            self.assertEqual(record.refused(text), refused)

    def test_operator_commands_are_read_from_the_project_and_the_managers_are_not(self):
        with tempfile.TemporaryDirectory() as home:
            place = Path(home, "d/projects/p")
            place.mkdir(parents=True)
            db = sqlite3.connect(place / "project.sqlite3")
            db.execute("create table events(id integer primary key,target,kind,detail,time)")
            db.executemany("insert into events(target,kind,detail,time) values(?,?,?,?)", [
                ("a", "workflow.step.retry", '{"actor":{"kind":"human"}}', 20), ("b", "service.bind", '{"actor":{"kind":"human"}}', 5),
                ("c", "workflow.step.retry", '{"actor":{"kind":"controller"}}', 30),
                ("d", "repository.connect", '{"actor":{"kind":"human"},"command_id":"delegation-repository:p"}', 40)])
            db.commit()
            db.close()
            found = list(record.Store(Path(home), "d", "p").operator_commands(10))
        self.assertEqual([(row["target"], row.get("by")) for row in found], [("a", None), ("d", "platform")])

    def test_refusals_are_read_again_after_finished_work_left_the_store(self):
        def reply(code):
            return json.dumps({"toolName": "t", "result": {"content": [{"text": json.dumps({"code": code, "message": "m"})}]}})
        with tempfile.TemporaryDirectory() as home:
            place = Path(home, "d/projects/p")
            place.mkdir(parents=True)
            db = sqlite3.connect(place / "project.sqlite3")
            db.execute("create table conversation_events(turn_id,kind,content,time)")
            db.execute("create table turns(id,client_message_id)")
            db.executemany("insert into conversation_events values('a','tool',?,20)", [(reply("first"),)] * 2000)
            db.commit()
            store = record.Store(Path(home), "d", "p")
            self.assertEqual(len(list(store.refusals(10))), 2000)
            # The workflow ended and its rows went to the archive; the next one starts from row 1.
            db.execute("delete from conversation_events")
            db.execute("insert into conversation_events values('b','tool',?,30)", (reply("second"),))
            db.commit()
            db.close()
            self.assertEqual([row["code"] for row in store.refusals(10)], ["second"])

    def test_a_manager_that_still_plans_has_no_workflow_to_read(self):
        class Host:
            def __init__(self, **data):
                self.data = {"status": "active", **data}

            def call(self, method, side, **params):
                return {"record": {"data": self.data}}
        with tempfile.TemporaryDirectory() as home, patch.object(scenario, "RUNS", Path(home)), patch("builtins.print"):
            run = scenario.Run("r", CASES[0], 1, "silent", "o/r", 1, 1, "c")
            run.home.mkdir()
            recorder = record.Recorder(run)
            self.assertIsNone(recorder.manager(Host(planning_instance_id="p"), "software", "o", "p"))
            self.assertEqual(recorder.manager(Host(planning_instance_id="p", root_instance_id="w"), "software", "o", "p"), "w")
            self.assertEqual(recorder.manager(Host(), "software", "o", "w"), "w")

    def test_the_same_state_is_written_once(self):
        with tempfile.TemporaryDirectory() as home, patch.object(scenario, "RUNS", Path(home)), patch("builtins.print"):
            run = scenario.Run("r", CASES[0], 1, "silent", "o/r", 1, 1, "c")
            run.home.mkdir()
            recorder = record.Recorder(run)
            for _ in range(2):
                recorder.write(step())
            record.Recorder(replace(run)).write(step())
            self.assertEqual(len(run.record.read_text().splitlines()), 1)


def data_set(home, written_in):
    """A data set of one project whose stored paths all lie in `written_in`."""
    root = f"{written_in}/software-development"
    project = home / "software-development/projects/p"
    (project / "execution/git-operations").mkdir(parents=True)
    (home / "core").mkdir()
    (home / "software-development" / relocate.MARKER).write_text(json.dumps({"host_root": str(written_in), "package_id": "software-development"}))
    (project / "execution/git-operations/worktree-1.json").write_text(json.dumps({"path": f"{root}/projects/p/execution/worktrees/a"}))
    tables = {
        home / "core/domain-packages.sqlite3": {
            "domain_storage(package_id, data_root)": [("software-development", None)],
            "domain_project_storage(project, data_root)": [("p", root)]},
        project / "project.sqlite3": {
            "projects(id, workspace)": [("p", f"{root}/projects/p/repository")],
            "extension_resources(id, data)": [("w", json.dumps({"path": f"{root}/projects/p/execution/worktrees/a"}))],
            "governance_records(id, data, immutable)": [("open", json.dumps({"root": f"{root}/projects/p"}), 0),
                                                        ("sealed", json.dumps({"root": f"{root}/projects/p"}), 1),
                                                        ("sibling", json.dumps({"root": f"{written_in}-old/x"}), 0)]}}
    for path, content in tables.items():
        db = sqlite3.connect(path)
        for table, rows in content.items():
            db.execute(f"create table {table}")
            db.executemany(f"insert into {table.split('(')[0]} values({','.join('?' * len(rows[0]))})", rows)
        db.commit()
        db.close()


class TwoPeople(unittest.TestCase):
    """Nobody may sign the gates of their own request, so an interactive run applies from outside the Host."""

    def submitted(self, mode):
        with tempfile.TemporaryDirectory() as folder:
            home, calls = Path(folder), []
            (home / "inputs").mkdir()
            (home / "inputs/request.md").write_text("要求")
            for name in scenario.settings("equipment_inspection")["files"]:
                (home / "inputs" / name).write_bytes(b"x")
            run = SimpleNamespace(home=home, case="equipment_inspection", name="r", approval_mode=mode, previous="", request_id="",
                                  repository="o/r", projects={"onboarding": "p"}, updated=lambda **kw: SimpleNamespace(**kw))

            def answer(who):
                def call(method, side=None, **params):
                    calls.append((who, method, params))
                    return {"service.grant": {"token": "t"}, "service.submit": {"request_id": "new"}}.get(method, {})
                return call
            client = SimpleNamespace(run=run, base="", call=answer("operator"), upload=lambda *a: calls.append(("operator", "upload", a)))
            with patch.object(operate, "Client", lambda run: client), patch.object(host.Applicant, "call", lambda self, m, **p: answer("applicant")(m, **p)), \
                    patch.object(host.Applicant, "upload", lambda self, *a: calls.append(("applicant", "upload", a))):
                operate.submit(run)
            kept = home / "applicant.token"
            return calls, oct(kept.stat().st_mode)[-3:] if kept.exists() else None

    def test_an_interactive_run_applies_from_outside_and_the_operator_only_admits(self):
        calls, mode = self.submitted("interactive")
        self.assertEqual({who for who, method, _ in calls if method in ("service.submit", "upload")}, {"applicant"})
        self.assertEqual([m for who, m, _ in calls if who == "operator"], ["service.publish", "service.grant"])
        self.assertEqual(mode, "600")

    def test_a_silent_run_is_the_operators_own_request(self):
        calls, mode = self.submitted("silent")
        self.assertEqual({who for who, _, _ in calls}, {"operator"})
        self.assertIsNone(mode)


class Restore(unittest.TestCase):
    """A copied data set opened the projects of the run it was copied from."""

    def test_a_copy_opens_its_own_projects_only(self):
        with tempfile.TemporaryDirectory() as folder:
            home = Path(folder).resolve() / "copy"
            home.mkdir()
            data_set(home, "/runs/first/data")
            self.assertEqual(relocate.relocate(home), "/runs/first/data")
            self.assertTrue(relocate.roots(home))
            self.assertTrue(all(Path(root).is_relative_to(home) for root in relocate.roots(home)))
            self.assertIn(str(home), (home / "software-development/projects/p/execution/git-operations/worktree-1.json").read_text())
            db = sqlite3.connect(home / "software-development/projects/p/project.sqlite3")
            stored = {name: json.loads(data)["root"] for name, data in db.execute("select id, data from governance_records")}
            db.close()
            self.assertTrue(stored["open"].startswith(str(home)))
            self.assertEqual(stored["sealed"], "/runs/first/data/software-development/projects/p")
            self.assertEqual(stored["sibling"], "/runs/first/data-old/x")
            # Repeating it changes nothing.
            self.assertEqual(relocate.relocate(home), str(home))

    def test_a_copy_that_still_names_another_folder_is_refused(self):
        with tempfile.TemporaryDirectory() as folder:
            home = Path(folder).resolve()
            data_set(home, "/runs/first/data")
            db = sqlite3.connect(home / "core/domain-packages.sqlite3")
            db.execute("update domain_storage set data_root='/runs/other/software-development'")
            db.commit()
            db.close()
            with self.assertRaises(SystemExit):
                relocate.relocate(home)


if __name__ == "__main__":
    unittest.main()
