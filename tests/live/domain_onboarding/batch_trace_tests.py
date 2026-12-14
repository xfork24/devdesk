"""Offline protocol tests only. The synthetic calls below never count as a live run."""

import hashlib
import json
import unittest
from copy import deepcopy
from unittest.mock import Mock, patch
from uuid import uuid4

import batch_trace as audit


class FinalTurn(unittest.TestCase):
    @staticmethod
    def state(status):
        return {"record": {"data": {"root_instance_id": "run", "status": status}}}

    @patch("time.sleep")
    def test_wait_for_commit_on_the_same_root(self, sleep):
        from intake_evidence import audit_controller

        client = Mock()
        client.call.side_effect = [self.state("active"), self.state("closed")]
        result = audit_controller(client, {}, "run", wait_for_close=True)
        self.assertEqual(result["status"], "closed")
        sleep.assert_called_once()
        for call in client.call.call_args_list:
            self.assertEqual(call.args, ("query.orchestration",))
            self.assertEqual(call.kwargs, {"root_instance_id": "run"})

    def test_partial_can_read_active_but_final_cannot_accept_blocked(self):
        from intake_evidence import audit_controller

        client = Mock()
        client.call.side_effect = [self.state("active"), self.state("blocked")]
        result = audit_controller(client, {}, "run", wait_for_close=False)
        self.assertEqual(result["status"], "active")
        with self.assertRaisesRegex(AssertionError, "blocked"):
            audit_controller(client, {}, "run", wait_for_close=True)


class Inspection(unittest.TestCase):
    def setUp(self):
        trial = {
            "project_id": "temporary",
            "archive_sha256": "archive",
            "input_digests": ["a", "b"],
            "workflow_ref": "workflow",
            "standard_ref": "standard",
        }
        materials = []
        refs = {}
        for name in audit.CASES:
            execution = str(uuid4())
            row = dict(
                **trial,
                case=name,
                source="isolated_host_rpc",
                execution_id=execution,
                status="failed" if name == "wrong_day" else "completed",
                revision=2 if name == "resubmitted" else 1,
                plan_digest="plan",
                build_id="build",
                requirements="h1",
            )
            text = json.dumps(row, sort_keys=True)
            digest = hashlib.sha256(text.encode()).hexdigest()
            materials.append({"text": text, "partial": False, "sha256": digest})
            refs[name] = {
                "material_id": name,
                "sha256": digest,
                "purpose": "trial-batch",
                "project_id": "source",
                "size": len(text.encode()),
            }
        trial["execution_id"] = json.loads(materials[1]["text"])["execution_id"]
        candidate = {
            "archive": {"sha256": "archive"},
            "sample": {"sha256": "sample"},
            "manifest": {"plan_digest": "plan"},
            "build_id": "build",
            "requirements": "h1",
            "trial": {"trial": trial, "batch_evidence": refs},
        }
        self.prepare(candidate, materials)

    def prepare(self, candidate, materials):
        # Cover a mixture of complete and shorthand material pins on two calls,
        # with starts/ends split across pages and native receipts in reverse order.
        self.case = {
            "root": "intake",
            "scope": {"project_id": "source", "domain_epoch": 1},
        }
        step = {
            "id": "execution",
            "session_id": "session",
            "turn_id": "turn",
            "agent_revision_id": "tester",
            "step": "acceptance",
            "outputs": {"result": "h2"},
        }
        self.view = {"runtime": {"steps": [step]}}
        self.checks = [json.loads(m["text"])["execution_id"] for m in materials]
        self.decision = {
            "execution_id": step["id"],
            "kind": "acceptance",
            "instance_id": self.case["root"],
            "output": "h2",
            "data": {
                "passed": True,
                "archive_sha256": candidate["archive"]["sha256"],
                "sample_sha256": candidate["sample"]["sha256"],
                "checks": self.checks,
            },
        }
        self.release = {"decisions": [self.decision], "builds": [{"value": candidate}]}
        self.starts, self.ends, self.records = [], [], []
        for i, group in enumerate((materials[:2], materials[2:])):
            pins = [
                candidate["trial"]["batch_evidence"][json.loads(m["text"])["case"]]
                for m in group
            ]
            if i == 1:
                pins = [{k: pin[k] for k in ("material_id", "sha256")} for pin in pins]
            args = {"operation": "inspect", "materials": pins}
            call = {"toolName": "devdesk_material_process", "toolCallId": str(i)}
            base = {"turn_id": "turn", "session_id": "session", "kind": "tool"}
            start = dict(**call, type="tool_execution_start", args=args)
            end = dict(
                **call,
                type="tool_execution_end",
                isError=False,
                result={"details": {"success": True}},
            )
            self.starts.append(
                dict(**base, sequence=i, id=f"s{i}", content=json.dumps(start))
            )
            self.ends.append(
                dict(**base, sequence=i + 2, id=f"e{i}", content=json.dumps(end))
            )
            req = {
                "project_id": self.case["scope"]["project_id"],
                "instance_id": self.case["root"],
                "caller": {
                    "turn_id": "turn",
                    "session_id": "session",
                    "execution_id": "execution",
                    "call_id": str(i),
                    "tool_ref": audit.TOOL,
                },
                "arguments": args,
            }
            content = {"materials": group}
            data = {
                "request": req,
                "platform_receipt": content,
                "status": "succeeded",
                "receipt": {"success": True, "structured_content": content},
            }
            self.records.insert(
                0, {"type": "platform_call", "data": data, "id": f"record{i}"}
            )

    def call(self, method, **params):
        self.assertEqual(params["project_id"], self.case["scope"]["project_id"])
        if method == "query.session":
            self.assertEqual(params["id"], "session")
            next_page = "cursor" in params
            return {
                "session": {
                    "project_id": params["project_id"],
                    "runtime_binding": {
                        "agent_configuration": {"agent_revision_id": "tester"}
                    },
                },
                "turns": [{"id": "turn", "status": "completed"}],
                "events": self.ends if next_page else self.starts,
                "next_cursor": None if next_page else {"page": 1},
            }
        self.assertEqual(method, "query.tool_calls")
        self.assertEqual(params["session_id"], "session")
        self.assertEqual(params["tool_ref"], audit.TOOL)
        offset = params["offset"]
        return {
            "records": self.records[offset : offset + 1],
            "total": len(self.records),
        }

    def inspect(self):
        return audit.review_pending(self, self.case, self.view, self.release)

    def test_combined_paginated_and_separate_reads(self):
        result = self.inspect()
        self.assertEqual(set(result["reads"]), set(audit.CASES))
        self.assertEqual(result["reads"]["corrected"]["record"], "record0")
        self.assertEqual(result["reads"]["resubmitted"]["end_event"], "e1")

    def test_same_archive_after_rework_uses_only_current_completed_build(self):
        from candidate_check import bound_candidate

        view = {
            "runtime": {
                "root_instance_id": "intake",
                "steps": [{"step": "build", "id": "new", "status": "completed"}],
            }
        }
        records = [
            {
                "key": "build:intake:" + name,
                "value": {"build_id": "build:intake:" + name, "archive": {"sha256": "a"}},
            }
            for name in ("old", "new")
        ]
        release = {"builds": records}
        self.assertIs(bound_candidate(release, "a", view), records[1]["value"])
        with self.assertRaises(AssertionError):
            bound_candidate(release, "different", view)
        view["runtime"]["steps"][0]["status"] = "queued"
        with self.assertRaises(AssertionError):
            bound_candidate(release, "a", view)
        view["runtime"]["steps"][0]["status"] = "completed"
        records.pop()
        with self.assertRaises(ValueError):
            bound_candidate(release, "a", view)

    def test_live_session_at_tail_and_nonempty_repeated_cursor(self):
        original = self.call
        repeated = False

        def tail(method, **params):
            page = original(method, **params)
            if method == "query.session":
                cursor = params.get("cursor")
                page["next_cursor"] = 2 if cursor is None else 4
                if cursor == 4 and not repeated:
                    page["events"] = []
            return page

        self.call = tail
        self.assertEqual(set(self.inspect()["reads"]), set(audit.CASES))
        repeated = True
        with self.assertRaises(AssertionError):
            self.inspect()

    def test_without_native_calls_or_completed_events(self):
        self.records, saved = [], self.records
        with self.assertRaisesRegex(AssertionError, "No matching"):
            self.inspect()
        self.records = saved
        self.ends.pop()
        with self.assertRaisesRegex(AssertionError, "No matching"):
            self.inspect()

    def test_foreign_call_and_unacknowledged_reads_not_counted(self):
        data = self.records[0]["data"]
        req = data["request"]
        caller = req["caller"]
        for field, key, value in (
            (req, "instance_id", "another"),
            (req, "project_id", "another"),
            (caller, "session_id", "another"),
            (caller, "turn_id", "another"),
            (caller, "execution_id", "another"),
            (caller, "call_id", "another"),
            (caller, "tool_ref", "another"),
            (data, "status", "failed"),
            (data["receipt"], "success", False),
        ):
            with self.subTest(field=key):
                original = field[key]
                field[key] = value
                with self.assertRaises(AssertionError):
                    self.inspect()
                field[key] = original

    def test_missing_id_or_abbreviated_id_in_h2_checks(self):
        self.checks[-1] = self.checks[-1][:-2]
        with self.assertRaisesRegex(AssertionError, "H2 checks omit"):
            self.inspect()

    def test_truncation_forgery_and_silent_substitution(self):
        data = self.records[0]["data"]
        result = data["platform_receipt"]["materials"][0]
        result["partial"] = True
        with self.assertRaises(AssertionError):
            self.inspect()
        result["partial"] = False
        result["text"] = result["text"].replace("build", "rogue")
        with self.assertRaises(AssertionError):
            self.inspect()
        result["text"] = result["text"].replace("rogue", "build")
        data["receipt"]["structured_content"] = deepcopy(data["platform_receipt"])
        result["sha256"] = "wrong"
        with self.assertRaises(AssertionError):
            self.inspect()


if __name__ == "__main__":
    unittest.main()
