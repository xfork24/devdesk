"""Every wait before a step is dispatched or accepted has a cause, or is reported as unexplained."""
import contextlib
import hashlib
import io
import json
import sqlite3
import tempfile
import unittest
import zipfile
from pathlib import Path

import step_gaps

ROOT = Path(__file__).resolve().parents[2]
FEATURE = "11111111-1111-4111-8111-111111111111"
T0 = 1_800_000_000_000


def step(key, dependencies=(), kind="agent", tags=(), confirmation="automatic"):
    return {"key": key, "dependencies": list(dependencies), "executor": {"type": kind}, "tags": list(tags),
            "confirmation": confirmation}


class Project:
    """A project database with the real schema and only the rows a scheduler leaves behind."""

    def __init__(self, home, *steps, concurrency=4, driver="agent-workflow"):
        self.home, self.path = home, home / "project.sqlite3"
        self.db = sqlite3.connect(self.path)
        self.db.executescript((ROOT / "sql/project/schema.sql").read_text())
        self.db.execute("PRAGMA foreign_keys=OFF")
        self.db.execute("INSERT INTO source_definitions(identity,revision,type,name,scope,refs,data) VALUES(?,?,?,?,?,?,?)",
                        ("flow", 1, "workflow", "flow", '"global"', "{}",
                         json.dumps({"scheduling": {"max_concurrency": concurrency}, "steps": list(steps)})))
        self.record("workflow_plan_revision", "plan", 0, plan={"workflow_ref": "flow:1"}, instance_id="root")
        if driver:
            self.record("workflow_driver", "root", 0, identity="workflow-driver:root", mode=driver, epoch=1)
        self.change(0, {"kind": "active_plan_revision_id", "value": "plan"}, status="running")

    def record(self, kind, definition, at, identity=None, **data):
        identity = identity or (definition if kind == "workflow_plan_revision" else f"{kind}:{definition}:{at}")
        self.db.execute("INSERT INTO governance_records(id,type,definition_id,scope,name,version,content_hash,refs,data,"
                        "immutable,revision,created_at) VALUES(?,?,?,'\"project:p\"','',1,'','{}',?,0,1,?)",
                        (identity, kind, definition, json.dumps(data), T0 + at))
        return identity

    def change(self, at, *changes, status=None, instance="root"):
        if status:
            changes = ({"kind": "status", "value": status}, *changes)
        detail = {"change": {"kind": "workflow.changed", "changes": list(changes)}, "instance_id": instance,
                  "root_instance_id": "root"}
        self.db.execute("INSERT INTO events(target,kind,detail,time) VALUES(?,?,?,?)",
                        (instance, "workflow.runtime", json.dumps(detail), T0 + at))

    def mark(self, at, name, status, execution=None):
        self.change(at, {"kind": "execution", "execution": {"execution_id": execution or name, "step": name, "status": status}})

    def run(self, name, queued, started, finished, accepted):
        self.mark(queued, name, "queued")
        self.mark(started, name, "running")
        self.mark(finished, name, "awaiting_acceptance")
        self.mark(accepted, name, "completed")

    def manager(self, *turns):
        controller = self.record("workflow_controller", "root", 0, root_instance_id="root", session_id="boss")
        self.record("controller_session", "boss", 0, controller_id=controller)
        for index, (started, finished) in enumerate(turns):
            self.db.execute("INSERT INTO turns(id,project_id,session_id,client_message_id,input,input_digest,status,consumed,"
                            "started,finished,revision) VALUES(?,'p','boss',?,'','','completed',1,?,?,1)",
                            (f"turn-{index}", f"m{index}", T0 + started, None if finished is None else T0 + finished))

    def status(self, at, turn, text):
        self.db.execute("INSERT INTO conversation_events(id,session_id,turn_id,sequence,deduplication_key,kind,content,time)"
                        " VALUES(?,'boss',?,?,?,'status',?,?)", (f"e{at}", turn, at, f"d{at}", text, T0 + at))


class StepGaps(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.home = Path(folder.name)

    def project(self, *steps, **options):
        """`first` ran from 1 to 2 s. What follows it is the case under test."""
        project = Project(self.home, step("first"), *(steps or [step("second", ["first"])]), **options)
        self.addCleanup(project.db.close)
        project.run("first", 0, 1000, 2000, 2000)
        return project

    def waits(self, project, **options):
        project.db.commit()
        return {(gap.step, gap.kind): gap for gap in step_gaps.gaps(project.path, **options)}

    def second(self, project, dispatched, **options):
        project.mark(0, "second", "queued")
        if dispatched is not None:
            project.mark(dispatched, "second", "running")
        return self.waits(project, **options)["second", "dispatch"]

    def test_a_step_is_ready_when_its_last_dependency_is_accepted(self):
        project = self.project()
        gap = self.second(project, 2150)
        self.assertEqual((gap.ready - T0, gap.ended - T0, gap.causes), (2000, 2150, {"unknown": 150}))

    def test_a_180_second_wait_without_evidence_is_unknown(self):
        gap = self.second(self.project(), 182_000)
        self.assertEqual((gap.cause, gap.causes), ("unknown", {"unknown": 180_000}))

    def test_a_flow_driven_by_hand_waits_for_its_operator(self):
        # The platform keeps no driver record for a workflow that was started by hand.
        for driver in (None, "manual"):
            with self.subTest(driver=driver), tempfile.TemporaryDirectory() as folder:
                self.home = Path(folder)
                project = self.project(driver=driver)
                self.assertEqual(self.second(project, 62_000).causes, {"operator": 60_000})
                project.db.close()

    def test_an_operator_cannot_dispatch_into_full_slots(self):
        project = self.project(step("second", ["first"]), step("other"), concurrency=1, driver="manual")
        project.run("other", 0, 1500, 30_000, 30_000)
        self.assertEqual(self.second(project, 32_000).causes, {"capacity": 28_000, "operator": 2000})

    def test_waiting_for_a_person(self):
        project = self.project()
        pending = project.record("workflow_pending_decision", "root", 3000, status="approved",
                                 request={"operation": "workflow.step.dispatch", "arguments": {"execution_id": "second"}})
        project.record("workflow_human_decision", pending, 60_000, approved=True)
        gap = self.second(project, 60_100)
        self.assertEqual(gap.causes, {"person": 57_000, "unknown": 1100})
        self.assertEqual(gap.cause, "person")

    def test_a_question_about_another_step_explains_nothing(self):
        project = self.project()
        project.record("workflow_pending_decision", "root", 2000, status="pending",
                       request={"operation": "workflow.step.accept", "arguments": {"execution_id": "elsewhere"}})
        self.assertEqual(self.second(project, 30_000).causes, {"unknown": 28_000})

    def test_a_paused_flow_waits_for_a_person(self):
        project = self.project()
        project.change(2000, {"kind": "paused", "value": True})
        project.change(20_000, {"kind": "paused", "value": False})
        self.assertEqual(self.second(project, 20_000).causes, {"person": 18_000})

    def test_a_manager_without_quota(self):
        project = self.project()
        project.manager((2000, 3000), (50_000, 51_000))
        project.status(3000, "turn-0", json.dumps({"code": "rate_limited", "message": "额度用尽"}))
        gap = self.second(project, 51_000)
        self.assertEqual(gap.causes, {"manager": 2000, "quota": 47_000})
        self.assertEqual(gap.cause, "quota")

    def test_full_concurrency(self):
        project = self.project(step("second", ["first"]), step("other"), concurrency=1)
        project.mark(0, "other", "queued")
        project.mark(2000, "other", "running")
        project.mark(30_000, "other", "awaiting_acceptance")
        self.assertEqual(self.second(project, 30_200).causes, {"capacity": 28_000, "unknown": 200})

    def test_a_free_slot_is_not_full_concurrency(self):
        project = self.project(step("second", ["first"]), step("other"), concurrency=2)
        project.mark(0, "other", "queued")
        project.mark(2000, "other", "running")
        self.assertEqual(self.second(project, 30_000).causes, {"unknown": 28_000})

    def test_a_running_child_workflow_takes_no_slot(self):
        project = self.project(step("second", ["first"]), step("tasks", kind="workflow"), concurrency=1)
        project.mark(0, "tasks", "queued")
        project.mark(2000, "tasks", "running")
        self.assertEqual(self.second(project, 30_000).causes, {"unknown": 28_000})

    def test_a_task_waits_for_the_task_it_builds_on(self):
        project = self.project()
        for name in ("one", "two"):
            project.record("workflow_instance", "flow", 0, identity=name, owner_id=f"task-{name}", steps=[], root_instance_id="root", project_id="p")
            project.change(0, {"kind": "active_plan_revision_id", "value": "plan"}, status="queued", instance=name)
            project.change(0, {"kind": "execution", "execution": {"execution_id": f"{name}-first", "step": "first",
                                                                  "status": "queued"}}, instance=name)
        project.record("workflow_children", "tasks", 0, children=["one", "two"], max_concurrency=2,
                       after={"task-two": ["task-one"]})
        project.change(100, status="running", instance="one")
        project.change(50_000, status="completed", instance="one")
        project.change(50_300, {"kind": "execution", "execution": {"execution_id": "two-first", "step": "first",
                                                                   "status": "running"}}, instance="two")
        project.db.commit()
        gap = next(gap for gap in step_gaps.gaps(project.path) if gap.execution == "two-first")
        self.assertEqual(gap.causes, {"earlier": 50_000, "unknown": 300})

    def test_the_manager_is_thinking(self):
        project = self.project()
        project.manager((2500, 40_000))
        self.assertEqual(self.second(project, 40_500).causes, {"manager": 37_500, "unknown": 1000})

    def test_a_delegation_under_way_holds_only_the_step_that_joins_it(self):
        project = self.project(step("second", ["first"], tags=["delegation-join"]), step("third", ["first"]))
        ticket = {"root": "root", "status": "accepted", "events": [
            {"status": "offered", "at": T0 + 1500}, {"status": "running", "at": T0 + 5000},
            {"status": "reported", "at": T0 + 90_000}, {"status": "accepted", "at": T0 + 95_000}]}
        project.db.execute("INSERT INTO extension_state VALUES('devdesk.workflow.delegation.v1','out:1',?,1,0,NULL,NULL)",
                           (json.dumps(ticket),))
        project.mark(0, "third", "queued")
        project.mark(90_000, "third", "running")
        self.assertEqual(self.second(project, 90_500).causes, {"delegation": 88_000, "unknown": 500})
        self.assertEqual(self.waits(project)["third", "dispatch"].causes, {"unknown": 88_000})

    def test_a_handover_waits_until_the_pilot_has_found_the_released_service(self):
        home = self.home / "data/domain/projects/p"
        home.mkdir(parents=True)
        project = Project(home, step("first"), step("second", ["first"], tags=["release-handover:verified"]), step("third", ["first"]))
        project.run("first", 0, 500, 1000, 2000)
        for name in ("second", "third"):
            project.mark(0, name, "queued")
            project.mark(90_000, name, "running")
        project.db.commit()
        self.assertEqual(self.waits(project)["second", "dispatch"].causes, {"pilot": 88_000})
        services = self.home / "data/core/domain-services.sqlite3"
        services.parent.mkdir()
        with contextlib.closing(sqlite3.connect(services)) as db:
            db.execute("CREATE TABLE entries(kind TEXT,k TEXT,v TEXT)")
            db.executemany("INSERT INTO entries VALUES(?,?,?)", [
                ("discovery", "earlier", json.dumps({"at": T0 + 100})), ("discovery", "this", json.dumps({"at": T0 + 80_000}))])
            db.commit()
        self.assertEqual(self.waits(project)["second", "dispatch"].causes, {"pilot": 78_000, "unknown": 10_000})
        self.assertEqual(self.waits(project)["third", "dispatch"].causes, {"unknown": 88_000})

    def test_a_stopped_host(self):
        project = self.project()
        record = self.home / "run.jsonl"
        record.write_text("".join(json.dumps({"kind": "host", "id": "host", "pid": pid, "at": T0 + at}) + "\n"
                                  for at, pid in ((0, 7), (3000, None), (63_000, 8))))
        gap = self.second(project, 64_000, down=step_gaps.host_windows([record], []))
        self.assertEqual(gap.causes, {"host": 60_000, "unknown": 2000})

    def test_a_launcher_log_also_shows_a_stopped_host(self):
        log = self.home / "host.log"
        log.write_text("DevDesk\n" + "".join(json.dumps({"type": "host_launcher", "event": event, "time": at}) + "\n" for event, at in (
            ("started", "2027-01-15T08:00:00+00:00"), ("exited", "2027-01-15T08:00:03+00:00"),
            ("started", "2027-01-15T08:01:03+00:00"))))
        self.assertEqual(step_gaps.host_windows([], [log]), [(T0 + 3000, T0 + 63_000)])

    def test_a_finished_step_waits_for_its_acceptance(self):
        project = self.project()
        project.mark(0, "second", "queued")
        project.mark(2000, "second", "running")
        project.mark(10_000, "second", "awaiting_acceptance")
        project.manager((11_000, 70_000))
        project.mark(70_000, "second", "completed")
        gap = self.waits(project)["second", "accept"]
        self.assertEqual((gap.ready - T0, gap.causes), (10_000, {"unknown": 1000, "manager": 59_000}))

    def test_a_confirmation_nobody_requested_yet_waits_for_a_person(self):
        project = self.project(step("second", ["first"], confirmation="human"))
        project.mark(0, "second", "queued")
        project.mark(2000, "second", "running")
        project.mark(10_000, "second", "waiting_confirmation")
        project.mark(50_000, "second", "completed")
        self.assertEqual(self.waits(project)["second", "accept"].causes, {"person": 40_000})

    def test_a_retry_is_ready_when_it_is_queued(self):
        project = self.project()
        project.mark(0, "second", "queued")
        project.mark(2000, "second", "running")
        project.mark(9000, "second", "failed")
        project.mark(9500, "second", "queued", "second-2")
        project.mark(19_500, "second", "running", "second-2")
        project.db.commit()
        found = [g for g in step_gaps.gaps(project.path) if g.execution == "second-2"]
        self.assertEqual([(g.ready - T0, g.wait) for g in found], [(9500, 10_000)])

    def test_an_execution_replaced_by_a_newer_one_stops_waiting_then(self):
        # A rework leaves the old execution as it was: queued, or finished and never accepted.
        project = self.project()
        project.mark(0, "second", "queued", "never-sent")
        project.mark(3000, "second", "queued", "rejected")
        project.mark(3100, "second", "running", "rejected")
        project.mark(5000, "second", "awaiting_acceptance", "rejected")
        project.mark(9000, "second", "queued", "again")
        project.mark(9200, "second", "running", "again")
        project.db.commit()
        found = [(gap.execution, gap.kind, gap.ready - T0, gap.ended - T0, gap.open)
                 for gap in step_gaps.gaps(project.path, until=T0 + 90_000) if gap.step == "second"]
        self.assertEqual(found, [("never-sent", "dispatch", 2000, 3000, False), ("rejected", "dispatch", 3000, 3100, False),
                                 ("rejected", "accept", 5000, 9000, False), ("again", "dispatch", 9000, 9200, False)])

    def test_an_execution_replaced_before_it_could_run_never_waited(self):
        project = self.project()
        project.mark(0, "second", "queued", "early")
        project.mark(1500, "second", "queued", "late")
        project.mark(2200, "second", "running", "late")
        project.db.commit()
        self.assertEqual([gap.execution for gap in step_gaps.gaps(project.path, until=T0 + 90_000) if gap.step == "second"], ["late"])

    def test_a_step_never_dispatched_is_waiting_until_the_end_of_the_observation(self):
        project = self.project()
        gap = self.second(project, None, until=T0 + 200_000)
        self.assertTrue(gap.open)
        self.assertEqual(gap.causes, {"unknown": 198_000})

    def test_a_step_whose_dependency_is_not_accepted_is_not_waiting(self):
        project = self.project(step("second", ["first"]), step("third", ["second"]))
        project.mark(0, "third", "queued")
        self.second(project, 2000)
        self.assertNotIn(("third", "dispatch"), self.waits(project, until=T0 + 90_000))

    def test_finished_work_that_was_packed_away_is_read_from_its_pack(self):
        project = self.project()
        project.mark(0, "second", "queued")
        project.mark(20_000, "second", "running")
        project.db.commit()
        packed = self.home / "feature.sqlite3"
        with contextlib.closing(sqlite3.connect(packed)) as copy:
            project.db.backup(copy)
        (self.home / "workflows").mkdir()
        pack = self.home / "workflows" / f"{FEATURE}.pack"
        with zipfile.ZipFile(pack, "w") as container:
            container.write(packed, "feature.sqlite3")
        for name, in project.db.execute("SELECT name FROM sqlite_schema WHERE type='trigger'").fetchall():
            project.db.execute(f'DROP TRIGGER "{name}"')
        for table in ("events", "governance_records", "source_definitions"):
            project.db.execute(f"DELETE FROM {table}")
        project.db.executescript("CREATE TABLE feature_archives(feature_id TEXT,digest TEXT); CREATE TABLE feature_cuts(feature_id TEXT);")
        project.db.execute("INSERT INTO feature_archives VALUES(?,?)", (FEATURE, hashlib.sha256(pack.read_bytes()).hexdigest()))
        project.db.execute("INSERT INTO feature_cuts VALUES(?)", (FEATURE,))
        self.assertEqual(self.waits(project)["second", "dispatch"].wait, 18_000)

    def test_a_project_without_any_workflow_event_is_an_error(self):
        project = self.project()
        project.db.execute("DELETE FROM events")
        with self.assertRaisesRegex(ValueError, "没有工作流事件"):
            self.waits(project)

    def test_the_report_lists_long_waits_and_counts_unexplained_minutes(self):
        project = self.project()
        self.second(project, 182_000)
        output = io.StringIO()
        with contextlib.redirect_stdout(output):
            self.assertEqual(step_gaps.main([str(self.home)]), 0)
        text = output.getvalue()
        for part in ("second", "180.0 秒", "原因不明", "超过 60 秒：1 次"):
            self.assertIn(part, text)
        with contextlib.redirect_stdout(io.StringIO()) as written:
            step_gaps.main([str(self.home), "--json"])
        self.assertEqual(json.loads(written.getvalue())["unexplained_over_60s"], 1)

    def test_the_database_is_only_read(self):
        project = self.project()
        self.second(project, 3000)
        before = hashlib.sha256(project.path.read_bytes()).hexdigest()
        self.waits(project)
        self.assertEqual(hashlib.sha256(project.path.read_bytes()).hexdigest(), before)


if __name__ == "__main__":
    unittest.main()
