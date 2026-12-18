"""Recovery guard tests only. No service, workflow or manager is launched."""

import json
import sqlite3
import tempfile
import unittest
from datetime import datetime, timedelta
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import Mock, patch

import engineering_resume as resume


class Recovery(unittest.TestCase):
    def setUp(self):
        self.reset = datetime(2030, 1, 1, tzinfo=resume.ZONE)
        failed = {"status": "failed", "reset": self.reset.isoformat()}
        self.report = {
            "online": True,
            "expires": (self.reset + timedelta(days=1)).isoformat(),
            "engineering": failed.copy(),
            "onboarding": failed.copy(),
        }

    def test_read_only_by_default(self):
        args = SimpleNamespace(execute=None)
        with (
            patch.object(
                resume,
                "inspect_trial",
                return_value=(None, self.report, None, None, None),
            ),
            patch.object(resume, "check_live"),
            patch.object(resume, "recover") as recover,
            patch("builtins.print"),
        ):
            resume.run(args)
            recover.assert_not_called()

    def test_offline_early_replay_and_order(self):
        report = self.report
        token = resume.digest(report)
        with self.assertRaisesRegex(ValueError, "reset"):
            resume.check_execution(
                report, "engineering", token, self.reset - timedelta(seconds=1)
            )
        with self.assertRaisesRegex(ValueError, "engineering"):
            resume.check_execution(report, "onboarding", token, self.reset)
        resume.check_execution(report, "engineering", token, self.reset)
        report["engineering"] = {"status": "active"}
        with self.assertRaisesRegex(ValueError, "digest"):
            resume.check_execution(report, "onboarding", token, self.reset)
        resume.check_execution(report, "onboarding", resume.digest(report), self.reset)
        report["online"] = False
        with self.assertRaisesRegex(ValueError, "Host"):
            resume.check_execution(
                report, "onboarding", resume.digest(report), self.reset
            )

    def test_active_child_unknown_effect_and_wrong_scope_block(self):
        state = {
            "status": "completed",
            "project_id": "p",
            "root_instance_id": "r",
            "paused": False,
            "cancel_requested": False,
            "steps": [{"status": "completed"}],
        }
        resume.quiescent(state, "p", "r", child=True)
        for change in (
            {"project_id": "other"},
            {"cancel_requested": True},
            {"status": "running"},
            {"steps": [{"status": "completed", "failure": {"effect": "unknown"}}]},
        ):
            with self.subTest(change=change), self.assertRaises(ValueError):
                resume.quiescent({**state, **change}, "p", "r", child=True)

    def test_unbound_ticket_or_changed_grant_blocks(self):
        grant = {
            "kind": "workflow.delegation.authorization",
            "root": "run",
            "destination": "target",
            "confirmation": "h1",
            "environment": "managed",
            "scope": "synthetic_only",
        }
        proof = {
            "confirmations": {"definition": "h1"},
            "request_id": "parent",
            "workflow_id": "run",
        }
        scope = {
            "engineering": {"project_id": "target"},
            "onboarding": {"project_id": "source"},
        }
        request = {
            "service": resume.SERVICE,
            "project_id": "source",
            "workflows": ["run"],
            "id": "parent",
            "status": "running",
            "root_request_id": "parent",
        }
        child = {
            "workflows": [],
            "ticket": {"delegation_id": "t", "source": "source", "workflow_id": "run"},
            "service": "software-development.package-delivery",
            "project_id": "target",
            "target_root": "f",
            "parent_request_id": "parent",
            "root_request_id": "parent",
            "status": "running",
            "input": {"request_key": "test", "request_revision": 1},
        }
        t = {
            "source": "source",
            "owner": "parent",
            "root": "run",
            "target_domain": resume.ENGINEERING,
            "request": {
                "destination": "target",
                "entry": resume.ENTRY,
                "request_key": "test",
                "revision": 1,
                "data": {"service": child["service"], "request_revision": 1},
            },
            "source_basis": {
                "confirmation_id": "h1",
                "contract": {"baseline_commit": "base"},
                "authorization_digest": resume.digest(grant),
            },
            "status": "running",
            "report": {"status": "running", "root": "f"},
            "service_baseline": "base",
            "target_root": "f",
            "id": "t",
            "service_binding": resume.digest(
                ["t", resume.ENTRY, "target", child["service"], child["input"]]
            ),
        }
        self.assertEqual(resume.signed_grant(t, proof, scope, request, child), grant)
        for change in (
            {"service_binding": None},
            {"source": "another"},
            {"question": {"id": "pending"}},
            {
                "source_basis": {
                    **t["source_basis"],
                    "authorization_digest": "different",
                }
            },
        ):
            with self.subTest(change=change), self.assertRaises(ValueError):
                resume.signed_grant({**t, **change}, proof, scope, request, child)

    def test_quota_read_requires_actual_provider_error_code(self):
        with tempfile.TemporaryDirectory() as tmp:
            folder = Path(tmp).resolve()
            db = sqlite3.connect(":memory:")
            self.addCleanup(db.close)
            db.executescript("""
            CREATE TABLE executions(started,session_id,protocol_artifact);
            CREATE TABLE artifacts(id,relative_path);
            INSERT INTO executions VALUES (1,'manager','ref');
            INSERT INTO artifacts VALUES ('ref','test.ndjson');
            """)
            file = folder / "test.ndjson"
            event = {
                "direction": "in",
                "frame": {
                    "type": "message_start",
                    "message": {
                        "role": "user",
                        "provider": "zai-coding-cn",
                        "stopReason": "error",
                        "errorMessage": "429: "
                        + json.dumps(
                            {"code": "1308", "message": "2030-01-01 00:00:00"}
                        ),
                    },
                },
            }
            file.write_text(json.dumps(event))
            with self.assertRaises(ValueError):
                resume.quota_reset(db, folder, "manager")
            event["frame"]["message"]["role"] = "assistant"
            file.write_text(json.dumps(event))
            self.assertEqual(resume.quota_reset(db, folder, "manager"), self.reset)

    def test_exactly_one_original_controller_and_no_dispatch(self):
        client = Mock()
        identity = {
            "role_ref": "manager",
            "agent_revision_id": "agent",
            "policy_digest": "policy",
            "harness_permission_ref": "permission",
        }
        self.report["engineering"].update(
            identity, id="ctrl", session_id="old", epoch=4, revision=12
        )
        self.report["scopes"] = {
            "engineering": {"project_id": "original", "domain_epoch": 2}
        }
        client.rpc.return_value = {
            "id": "ctrl",
            "controller": {
                **identity,
                "epoch": 5,
                "status": "active",
                "predecessor_session_id": "old",
            },
        }
        with (
            tempfile.TemporaryDirectory() as tmp,
            patch.object(resume, "datetime", wraps=datetime) as clock,
            patch("builtins.print"),
        ):
            clock.now.return_value = self.reset
            resume.recover(
                client,
                Path(tmp),
                self.report,
                "engineering",
                resume.digest(self.report),
            )
            client.rpc.assert_called_once()
            command, args = client.rpc.call_args.args
            self.assertEqual(command, "orchestration.resume")
            self.assertEqual(
                (args["target"], args["expected_revision"], args["payload"]),
                ("ctrl", 12, {"epoch": 4}),
            )
            self.assertEqual(args["project_id"], "original")
            with self.assertRaisesRegex(ValueError, "receipt"):
                resume.recover(
                    client,
                    Path(tmp),
                    self.report,
                    "engineering",
                    resume.digest(self.report),
                )
            client.rpc.assert_called_once()

    def test_no_rpc_if_digest_mismatched(self):
        client = Mock()
        with self.assertRaises(ValueError):
            resume.recover(client, Path("."), self.report, "engineering", "wrong")
        client.rpc.assert_not_called()


if __name__ == "__main__":
    unittest.main()
