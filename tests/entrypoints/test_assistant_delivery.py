"""Production handoff gates. No access to a user's station or GitHub."""

import sys
import tempfile
import unittest
from copy import deepcopy
from pathlib import Path
from unittest.mock import Mock, patch

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts/release"))
import assistant_delivery as ops


class Handoff(unittest.TestCase):
    def setUp(self):
        self.grant = {
            "project": "p",
            "workflow": "w:1",
            "destination": {"repository": "a/b", "mainline": "acceptance/topic"},
        }
        self.req = {"project": "p", "entity": "f", "execution": "x"}
        self.item = {
            "project_id": "p",
            "record": {
                "id": "x",
                "data": {
                    "owner_id": "f",
                    "root_instance_id": "x",
                    "workflow_ref": "w:1",
                    "status": "completed",
                    "paused": False,
                    "cancel_requested": False,
                },
            },
            "delivery": {
                "instance_id": "x",
                "owner_id": "f",
                "merged": True,
                "synchronized": True,
                "merged_revision": "a" * 40,
                "pull_request_url": "https://github.com/a/b/pull/4",
                "pull_request_number": 4,
            },
        }

    def test_domain_clock_is_not_a_project_binding(self):
        api = Mock()
        api.rpc.return_value = {
            "epoch": 20,
            "domains": [
                {"active": {"digest": "a"}, "epoch": 19},
                {"active": {"digest": "b"}, "epoch": 20},
            ],
        }
        self.assertEqual(ops.binding_epoch(api, "a"), 19)
        with self.assertRaises(ValueError):
            ops.binding_epoch(api, "gone")
        api.rpc.return_value["domains"].append({"active": {"digest": "a"}, "epoch": 20})
        with self.assertRaises(ValueError):
            ops.binding_epoch(api, "a")

    def test_inspection_requires_original_bound_plan_and_live_identity(self):
        with tempfile.TemporaryDirectory() as temp:
            s = object.__new__(ops.Supervisor)
            s.root = Path(temp)
            folder = s.root / "bootstrap"
            folder.mkdir()
            plan = {"id": "bootstrap"}
            ops.exclusive(folder / "plan.json", plan)
            state = {
                "status": "verified",
                "successor": "new",
                "pid": 2,
                "web_digest": "w",
                "binary": "b",
            }
            ops.exclusive(folder / "state.json", state)
            s.probe = Mock(return_value=dict(state))
            ops.exclusive(folder / "intent", {"approval": "other"})
            with self.assertRaisesRegex(ValueError, "Unbound"):
                s.inspect("bootstrap")
            s.probe.assert_not_called()
            ops.atomic(folder / "intent", {"approval": ops.fingerprint(plan)})
            self.assertEqual(s.inspect("bootstrap"), state)
            s.probe.assert_called_once_with(plan, False, historical=True)
            s.probe.return_value["pid"] = 3
            with self.assertRaisesRegex(ValueError, "Instance changed"):
                s.inspect("bootstrap")

    def test_degraded_successor_can_be_restored_but_never_another_instance(self):
        with tempfile.TemporaryDirectory() as temp:
            s = object.__new__(ops.Supervisor)
            s.root = s.runtime = s.data = Path(temp)
            s.port, s.r = 1, {}
            folder = s.root / "bootstrap"
            prev = folder / "previous"
            (prev / "web").mkdir(parents=True)
            (prev / "web/index.html").write_text("old")
            (prev / "devdesk-host").write_text("old")
            plan = {
                "id": "bootstrap",
                "recipe": ops.fingerprint(s.r),
                "binary": {"sha256": "new"},
                "previous": ops.digest(prev / "devdesk-host"),
                "previous_web": ops.tree(prev / "web"),
            }
            approval = ops.fingerprint(plan)
            ops.exclusive(folder / "plan.json", plan)
            ops.exclusive(folder / "intent", {"approval": approval})
            ops.exclusive(
                folder / "state.json",
                {
                    "status": "verified",
                    "successor": "second",
                    "pid": 2,
                    "binary": "new",
                },
            )
            s.record, s.start, s.stop = Mock(), Mock(), Mock()
            s.probe = Mock(return_value={"successor": "third"})
            with (
                patch.object(ops, "Api") as api,
                patch.object(ops, "process", return_value=2),
                patch.object(ops, "serving", return_value=2),
            ):
                caps = api.return_value.capabilities
                caps.return_value = {"lifecycle": {"instance_id": "other"}}
                with self.assertRaisesRegex(ValueError, "different instance"):
                    s.restore("bootstrap", approval)
                s.stop.assert_not_called()
                s.record.assert_not_called()
                caps.return_value = {"lifecycle": {"instance_id": "second"}}
                s.restore("bootstrap", approval)
            s.stop.assert_called_once_with(api.return_value, "second", 2)
            s.start.assert_called_once_with(prev)
            s.probe.assert_called_once_with(plan, True)

    def test_original_case_preserves_json_types(self):
        case = {"path": ["version"], "expected": 1}
        ops.check_case({"version": 1}, case)
        for value in (True, 1.0, "1", None, {}):
            with self.subTest(value=value), self.assertRaises(ValueError):
                ops.check_case({"version": value}, case)

    def test_credential_timeout_does_not_take_service_down(self):
        with tempfile.TemporaryDirectory() as temp:
            s = object.__new__(ops.Supervisor)
            s.root = Path(temp)
            s.check_files = Mock()
            s.check_credentials = Mock(side_effect=TimeoutError)
            s.stop = Mock()
            folder = s.root / "bootstrap"
            folder.mkdir()
            plan = {"id": "bootstrap"}
            ops.exclusive(folder / "plan.json", plan)
            with self.assertRaises(TimeoutError):
                s.apply("bootstrap", ops.fingerprint(plan))
            s.stop.assert_not_called()
            self.assertFalse((folder / "intent").exists())

    def test_all_workspaces_block_unresolved_writes(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp).resolve()
            global_db = root / "core/conversations/global/project.sqlite3"
            project = root / "domain/projects/p/project.sqlite3"
            for path in (global_db, project):
                path.parent.mkdir(parents=True)
                db = ops.sqlite3.connect(path)
                db.executescript("""
                    CREATE TABLE turns(status TEXT);
                    CREATE TABLE workflow_display_steps(data JSON);
                    CREATE TABLE extension_operations(status TEXT,runnable INTEGER,blocking INTEGER,review_required INTEGER);
                    INSERT INTO turns VALUES ('queued');
                    INSERT INTO workflow_display_steps VALUES ('{"status":"waiting_confirmation"}');
                """)
                db.close()
            ops.no_active_work(root)
            for path, stmt in (
                (global_db, "INSERT INTO turns VALUES ('running')"),
                (
                    project,
                    "INSERT INTO extension_operations VALUES ('needs_reconciliation',0,0,0)",
                ),
                (
                    project,
                    """INSERT INTO workflow_display_steps VALUES ('{"status":"running"}')""",
                ),
            ):
                db = ops.sqlite3.connect(path)
                db.execute(stmt)
                db.commit()
                with self.assertRaises(ValueError):
                    ops.no_active_work(root)
                db.executescript(
                    "DELETE FROM turns; DELETE FROM extension_operations; DELETE FROM workflow_display_steps;"
                )
                db.close()
                ops.no_active_work(root)

    def test_corrective_handoff_requires_cancelled_job_and_exact_evidence(self):
        with tempfile.TemporaryDirectory() as temp:
            project = Path(temp).resolve() / "p"
            op = str(ops.uuid.uuid4())
            job = project / "execution/tests" / op
            job.mkdir(parents=True)
            recovery = {"project": "p", "execution": op, "request": "review"}
            for name, body in [
                ("job.json", {"start_dispatched": False}),
                ("export-intent.json", {"project_id": "p"}),
                ("export-manifest.json", []),
            ]:
                ops.exclusive(job / name, body)
                recovery[name] = ops.digest(job / name)
            db = ops.sqlite3.connect(":memory:")
            self.addCleanup(db.close)
            db.execute("CREATE TABLE governance_records(type TEXT,id TEXT,data TEXT)")
            for kind, key, record in [
                (
                    "workflow_reconciliation",
                    "review",
                    {
                        "actor": {"kind": "human"},
                        "resolution": "not_applied",
                        "status": "unresolved",
                        "evidence": "export",
                        "execution_id": op,
                        "instance_id": "x",
                    },
                ),
                (
                    "workflow_instance",
                    "x",
                    {
                        "cancel_requested": True,
                        "project_id": "p",
                        "status": "needs_reconciliation",
                    },
                ),
                (
                    "platform_call",
                    op,
                    {
                        "cancel_requested": True,
                        "status": "needs_reconciliation",
                        "handler": "tests.project",
                        "request": {"instance_id": "x", "execution_id": op},
                    },
                ),
            ]:
                db.execute(
                    "INSERT INTO governance_records VALUES(?,?,?)",
                    (kind, key, ops.json.dumps(record)),
                )
            with patch.object(
                ops.subprocess, "check_output", return_value=b""
            ) as docker:
                self.assertEqual(ops.cancelled_export(db, project, recovery), op)
                stop = job / "cancelled.json"
                ops.exclusive(
                    stop,
                    {
                        "operation_id": "other",
                        "phase": "proved",
                        "writer_revoked": True,
                    },
                )
                with self.assertRaisesRegex(ValueError, "Unverified stop"):
                    ops.cancelled_export(db, project, recovery)
                ops.atomic(
                    stop,
                    {"operation_id": op, "phase": "proved", "writer_revoked": True},
                )
                self.assertEqual(ops.cancelled_export(db, project, recovery), op)
                docker.return_value = b"exists"
                with self.assertRaisesRegex(ValueError, "container"):
                    ops.cancelled_export(db, project, recovery)
                docker.return_value = b""
                (job / "work").mkdir()
                with self.assertRaisesRegex(ValueError, "started"):
                    ops.cancelled_export(db, project, recovery)
                (job / "work").rmdir()
                ops.atomic(job / "job.json", {"start_dispatched": True})
                with self.assertRaisesRegex(ValueError, "Changed incident"):
                    ops.cancelled_export(db, project, recovery)
                recovery["job.json"] = ops.digest(job / "job.json")
                with self.assertRaisesRegex(ValueError, "started"):
                    ops.cancelled_export(db, project, recovery)
                db.execute(
                    "UPDATE governance_records SET data=json_set(data,'$.cancel_requested',0) WHERE id='x'"
                )
                with self.assertRaisesRegex(ValueError, "cancelled"):
                    ops.cancelled_export(db, project, recovery)

    def test_release_cannot_supply_its_own_binary(self):
        s = object.__new__(ops.Supervisor)
        with self.assertRaisesRegex(ValueError, "reviewed source"):
            s.stage("f" * 64, Path("."), Path("wrong"), Path("fake"))

    def test_exact_delivery(self):
        self.assertEqual(ops.verify_delivery(self.grant, self.req, self.item), "a" * 40)
        for key, value in (
            ("merged", False),
            ("synchronized", False),
            ("instance_id", "z"),
            ("owner_id", "u"),
            ("merged_revision", "HEAD"),
            ("pull_request_url", "https://github.com/a/b/pull/3"),
        ):
            item = deepcopy(self.item)
            item["delivery"][key] = value
            with self.subTest(key=key), self.assertRaises(ValueError):
                ops.verify_delivery(self.grant, self.req, item)
        for key, value in (
            ("paused", True),
            ("cancel_requested", True),
            ("workflow_ref", "w:2"),
            ("status", "running"),
        ):
            item = deepcopy(self.item)
            item["record"]["data"][key] = value
            with self.subTest(key=key), self.assertRaises(ValueError):
                ops.verify_delivery(self.grant, self.req, item)

    def test_protected_target(self):
        self.grant["destination"]["mainline"] = "main"
        with (
            patch.object(ops.subprocess, "check_output") as run,
            self.assertRaises(ValueError),
        ):
            ops.remote_head(self.grant)
        run.assert_not_called()

    def test_approval_or_claim_does_not_restart(self):
        with tempfile.TemporaryDirectory() as temp:
            s = object.__new__(ops.Supervisor)
            s.root = Path(temp)
            folder = s.root / "bootstrap"
            folder.mkdir()
            s.start = Mock()
            s.stop = Mock()
            plan = {"id": "bootstrap"}
            ops.exclusive(folder / "plan.json", plan)
            with self.assertRaises(ValueError):
                s.apply("bootstrap", "bad")
            ops.exclusive(folder / "intent", {"approval": ops.fingerprint(plan)})
            self.assertEqual(
                s.apply("bootstrap", ops.fingerprint(plan))["status"],
                "needs_reconciliation",
            )
            s.start.assert_not_called()
            s.stop.assert_not_called()


if __name__ == "__main__":
    unittest.main()
