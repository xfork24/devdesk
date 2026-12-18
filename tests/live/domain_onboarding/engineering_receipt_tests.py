"""Offline checks for signed Feature gates in a multi-revision evidence directory."""

import json
import tempfile
import unittest
from pathlib import Path
from unittest.mock import Mock

from engineering_approval import digest
from engineering_evidence_run import service_approvals


class ServiceApprovalTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.out = Path(tmp.name)
        self.folder = self.out / "approvals"
        self.folder.mkdir()
        self.client = Mock(project="project", domain_epoch=1)
        self.runtime = {"project_id": "project", "root_instance_id": "run", "steps": []}
        self.rows, self.decisions = [], {}
        for gate in ("requirements_review", "design_review", "plan_review", "approval"):
            step = {
                "step": gate,
                "input_digest": "input",
                "outputs": {},
                "plan_revision_id": "plan",
            }
            self.runtime["steps"].append(dict(step, id=gate, status="completed"))
            args = dict(step, instance_id="run", execution_id=gate)
            request = {"operation": "workflow.step.confirm", "arguments": args}
            ref = "signed-" + gate
            self.rows.append(
                {
                    "id": gate,
                    "instance_id": "run",
                    "step": gate,
                    "status": "approved",
                    "signed_decision_id": ref,
                }
            )
            result = {"id": gate, "status": "approved", "decision_ref": ref}
            data = {"request": request, "status": "approved", "decision_ref": ref}
            self.decisions[gate] = {
                "id": gate,
                "definition_id": "run",
                "data": data,
                "signed_reason": "checked",
            }
            snapshot = {
                "project": "project",
                "epoch": 1,
                "request": {"id": gate, "data": {"request": request}},
            }
            token = digest(snapshot)
            (self.folder / (token + ".json")).write_text(json.dumps(snapshot))
            receipt = {
                "request": gate,
                "snapshot": token,
                "opinion": "checked",
                "result": result,
            }
            (self.folder / (gate + "-receipt.json")).write_text(json.dumps(receipt))
        self.client.rpc.side_effect = self.rpc

    def rpc(self, method, params):
        self.assertEqual(method, "query.orchestration")
        self.assertEqual(params["root_instance_id"], "run")
        if params["view"] == "decision":
            return self.decisions[params["id"]]
        if "decision_before" not in params:
            return {"records": self.rows[:2], "next_decision_before": 11}
        self.assertEqual(params["decision_before"], 11)
        return {"records": self.rows[2:], "next_decision_before": None}

    def audit(self):
        return service_approvals(self.client, self.out, "run", self.runtime)

    def test_older_feature_receipts_cannot_fill_a_missing_gate(self):
        (self.folder / "old-receipt.json").write_text("{}")
        self.assertEqual(len(self.audit()), 4)
        self.rows[-1]["instance_id"] = "old-feature"
        with self.assertRaises(AssertionError):
            self.audit()

    def test_replaced_execution_or_wrong_signature_is_rejected(self):
        args = self.decisions["approval"]["data"]["request"]["arguments"]
        args["execution_id"] = "superseded"
        with self.assertRaises(AssertionError):
            self.audit()
        args["execution_id"] = "approval"
        self.rows[-1]["signed_decision_id"] = "unrelated"
        with self.assertRaises(AssertionError):
            self.audit()
