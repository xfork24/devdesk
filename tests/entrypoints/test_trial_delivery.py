"""File proof unit tests. No running Host, credentials, or production packages."""

import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import Mock, patch

sys.path.insert(
    0, str(Path(__file__).resolve().parents[2] / "sdk/domain/lib/materials")
)
from inputs import Invalid, digest
from service_trial import (
    ServiceClient, keeps_state, page_cell_problems, page_layout, run_services, trial_mode, trial_seconds,
)


class FormFrameTests(unittest.TestCase):
    def test_form_sampling_preserves_source_coordinates_and_bounds_upscaling(self):
        from io import BytesIO
        from PIL import Image
        from ocr_engines import crops

        frame = [0.05, 0.05, 0.9, 0.9]
        for size, reference, target in [
            ((800, 1200), frame, (1000, 1500)),
            ((1200, 800), frame, (1500, 1000)),
            ((160, 200), frame, (320, 400)),
            ((1200, 1600), frame, None),
            ((800, 1200), None, None),
        ]:
            data = BytesIO()
            Image.new("RGB", size, "white").save(data, format="PNG")
            regions = [{"rect": [0.25, 0.25, 0.5, 0.5]}]
            with tempfile.TemporaryDirectory() as tmp:
                crops("form.png", data.getvalue(), regions, tmp, reference)
            tr = regions[0]["transform"]
            self.assertEqual(tr.get("sampling_size"), target)
            w, h = size
            self.assertEqual(tr["oriented_xyxy"], (w//4, h//4, 3*w//4, 3*h//4))
            if target:
                w, h = target
                self.assertEqual(tr["sampling_xyxy"], (w//4, h//4, 3*w//4, 3*h//4))

    def align(self, x_lines, y_lines, ref=(0.05, 0.05, 0.9, 0.9)):
        from ocr_engines import align_form_regions

        # One-dimensional ink projections only, including a scanner stripe.
        image = Mock(size=(1000, 1000))
        ink = image.convert.return_value.point.return_value
        ink.resize.return_value.tobytes.side_effect = [
            bytes(80 if i in lines else 0 for i in range(1000))
            for lines in (x_lines, y_lines)
        ]
        cells = [{"rect": [0.05, 0.05, 0.45, 0.45]}]
        align_form_regions(image, cells, ref)
        return cells[0]["rect"]

    def test_uses_printed_form_instead_of_scanner_stripe(self):
        rect = self.align({100, 101, 898, 899, 999}, {20, 21, 978, 979})
        for actual, expected in zip(rect, [0.1, 0.02, 0.4, 0.48]):
            self.assertAlmostEqual(actual, expected)

    def test_does_not_adjust_when_extent_is_ambiguous_or_unchanged(self):
        for xs in (set(), {200, 210, 600, 610}, {50, 51, 948, 949}):
            with self.subTest(xs=xs):
                rect = self.align(xs, {50, 51, 948, 949})
                self.assertEqual(rect, [0.05, 0.05, 0.45, 0.45])


class TrialFiles(unittest.TestCase):
    def test_columns_are_verified_on_download_independently_of_the_writer(self):
        from io import BytesIO
        from openpyxl import Workbook
        from service_trial import verify_headers

        def output(row):
            book = Workbook()
            sheet = book.active
            sheet.append(row)
            buf = BytesIO()
            book.save(buf)
            return buf.getvalue()

        headers = [{"sheet": "Sheet", "start": "A1", "width": 2,
                    "sha256": digest('["姓名","编号"]'.encode())}]
        self.assertEqual(verify_headers(output(["姓名", "编号"]), "check.xlsx", headers), 2)
        for row in [["编号", "姓名"], ["A", "001"], ["姓名", "=1"]]:
            with self.assertRaises(Invalid):
                verify_headers(output(row), "check.xlsx", headers)

    def test_dual_mode_selects_interaction_only_for_signed_answers(self):
        modes = ["none", "interactive"]
        sample = {"responses": [{"role": "requester"}]}
        self.assertEqual(trial_mode(sample, modes), "interactive")
        self.assertEqual(trial_mode({}, modes), "none")
        self.assertEqual(trial_mode({}, ["interactive"]), "interactive")
        self.assertEqual(trial_mode(dict(sample, interaction_mode="none"), modes), "none")

    def test_recognition_can_finish_within_its_l1_budget(self):
        manifest = {"services": [{"id": "read", "version": 2, "materials": ["recognize"]}]}
        self.assertGreater(trial_seconds(manifest, ("read", 2)), 68)
        self.assertEqual(trial_seconds(manifest, ("read", 1)), 40)

    def test_requester_answers_from_the_submitting_client(self):
        self.row["files"] = []
        replies = iter([
            {"status": "waiting_interaction", "interaction": {
                "interaction_id": "i", "revision": 1, "data": {},
                "role": "requester", "actions": ["confirm"]}},
            self.row,
        ])
        submitted = []
        answered = []

        def call(op, **kwargs):
            if op == "describe":
                return {"id": self.client.scope["service"], "modes": ["none", "interactive"]}
            if op == "submit":
                submitted.append(kwargs["interaction_mode"])
                return {"digest": "current", "request_id": "req"}
            if op == "get":
                return next(replies)
            self.assertEqual(op, "respond")
            answered.append(kwargs["answer"])

        self.client.call = call
        case = {"input": self.row["input"], "kind": "positive", "expected": {"total": 5},
                "responses": [{"role": "requester", "action": "confirm", "answer": {"x": "5"}}]}
        self.client.exercise(None, case, None)
        self.assertEqual(submitted, ["interactive", "interactive"])
        self.assertEqual(answered, [{"x": "5"}])

    def setUp(self):
        self.body = b"line,quantity\n1,5\n"
        self.sha = digest(self.body)
        self.file = {
            "kind": "final",
            "file_id": "f",
            "sha256": self.sha,
            "name": "details.csv",
            "revision": 1,
            "size": len(self.body),
        }
        self.row = {
            "digest": "current",
            "status": "completed",
            "input": {"batch": 7},
            "files": [self.file],
            "result": {"total": 5, "receipt": {"file_id": "f"}},
        }
        self.client = object.__new__(ServiceClient)
        self.client.target = "current"
        self.client.scope = {
            "service": "example.run",
            "version": 1,
            "project_id": "trial",
        }
        self.client.call = lambda op, **_: {
            "describe": {"id": self.client.scope["service"]},
            "submit": {"digest": "current", "request_id": "req"},
            "get": self.row,
        }[op]
        self.client.request = lambda _: self.body

    def exercise(self, sample_sha=None, pilot_sha=None):
        def expected(sha):
            return {"total": 5, **({"receipt": {"$sha256": sha}} if sha else {})}

        case = {
            "kind": "positive",
            "input": self.row["input"],
            "expected": expected(sample_sha),
        }
        first = {"input": self.row["input"], "expected": expected(pilot_sha)}
        with tempfile.TemporaryDirectory() as folder:
            result = self.client.exercise(None, case, Path(folder), first)
            self.assertEqual((Path(folder) / self.sha).read_bytes(), self.body)
            self.assertEqual(result["actual"]["receipt"]["sha256"], self.sha)
            self.assertEqual(result["operations"].count("service.file"), 1)
            self.assertEqual(result["expected"], expected(sample_sha))
            return result

    def test_digest_on_either_or_both_inputs(self):
        for trial in (self.sha, None):
            for first in (self.sha, None):
                with self.subTest(trial=trial, first=first):
                    result = self.exercise(trial, first)
                    self.assertEqual(
                        result.get("first_files", {}),
                        {} if first else {"receipt": self.sha},
                    )

    def test_cannot_override_either_signed_digest(self):
        for trial, first in [(self.sha, "x"), ("x", None), (None, "x")]:
            with self.assertRaises(Invalid):
                self.exercise(trial, first)

    def test_rejects_unbound_extra_file_and_wrong_download(self):
        self.row["files"].append({**self.file, "file_id": "other"})
        with self.assertRaises(Invalid):
            self.exercise()
        self.row["files"].pop()
        self.client.request = lambda _: b"wrong"
        with self.assertRaises(Invalid):
            self.exercise()



class PlatformDirectory(unittest.TestCase):
    def test_stale_hidden_or_misbound_services_do_not_start_a_trial(self):
        service = {"id": "demo.read", "version": 2}
        business = {"id": "daily", "services": [service]}
        manifest = {"id": "demo", "businesses": [business]}
        plan = {"service": service["id"], "version": 2, "business_id": "daily", "page": "platform"}
        package = {**manifest, "digest": "candidate"}
        for active in [
            dict(package, digest="previous"),
            dict(package, id="other"),
            dict(package, businesses=[dict(business, id="another")]),
            dict(package, businesses=[dict(business, entry="ui/web/service.mjs")]),
            dict(package, businesses=[dict(business, services=[])]),
            dict(package, businesses=[dict(business, services=[dict(service, version=1)])]),
        ]:
            with self.subTest(active=active):
                admin = Mock()
                admin.call.return_value = {"domains": [active]}
                with self.assertRaisesRegex(Invalid, "平台目录"):
                    run_services(admin, manifest, plan, "candidate", 1, None)
                admin.call.assert_called_once_with("query.domain.active")


class RestartProof(unittest.TestCase):
    """Persistence is proven for any service that declares a write to storage."""

    def run_trial(self, operations, after=None):
        service = {"id": "orders.ledger", "version": 1, "operations": operations}
        manifest = {"id": "orders", "version": "0.1.0", "requires": {}, "services": [service],
                    "businesses": [{"id": "ledger", "services": [{"id": "orders.ledger", "version": 1}]}]}
        case = {"kind": "positive", "input": {}, "expected": {"balance": 5}}
        plan = {"service": "orders.ledger", "version": 1, "business_id": "ledger",
                "cases": [case, {**case, "kind": "regression", "expected": {"balance": 7}}]}
        results = iter([{"balance": 5}, after or {"balance": 5}])
        client = Mock()
        client.exercise.side_effect = lambda _a, sample, *_, **__: {"kind": sample["kind"], "request_id": "r"}
        client.call.side_effect = lambda *_, **__: {
            "status": "completed", "digest": "candidate", "result": next(results)}
        admin = Mock()
        admin.call.side_effect = lambda op, **_: {"id": "p"} if op == "domain.project.create" else {"digest": "candidate"}
        admin.restart.return_value = admin
        with patch("service_trial.ServiceClient", return_value=client):
            return admin, run_services(admin, manifest, plan, "candidate", 1, None)["trial"]["cases"]

    def test_declared_writes_are_read_back_after_a_restart(self):
        admin, cases = self.run_trial({"save": {"kind": "command", "target": "t", "effect": "state_put"}})
        admin.restart.assert_called_once()
        self.assertTrue(cases[0]["restart_verified"])
        with self.assertRaisesRegex(Invalid, "重启后"):
            self.run_trial({"save": {"kind": "command", "target": "t", "effect": "state_put"}}, {"balance": 0})

    def test_a_service_without_writes_is_not_restarted(self):
        admin, cases = self.run_trial({"get": {"kind": "query", "target": "t", "effect": "state_get"}})
        admin.restart.assert_not_called()
        self.assertNotIn("restart_verified", cases[0])
        self.assertFalse(keeps_state({"services": [{"id": "a", "version": 1}]}, ("a", 1)))


class PageCells(unittest.TestCase):
    """The platform page draws cell boxes on images[file]: file is 0-based."""

    def test_cells_address_records_without_changing_wire_keys(self):
        for base in (0, 1):
            data = {
                "rows": [{"row": base, "values": {"load": "12"}}],
                "keys": [{"key": f"{base}:load", "confidence": 0.6, "file": 0}],
                "cells": [{"row": base, "field": "load", "confidence": 0.6, "file": 0}],
            }
            self.assertEqual(page_cell_problems(data, 1), [])
            data["keys"][0]["key"] = f"{1-base}:load"
            self.assertIn("keys[0]", page_cell_problems(data, 1)[0])
            data["cells"][0]["field"] = "unknown"
            self.assertEqual(len(page_cell_problems(data, 1)), 2)

    def test_names_come_from_the_service_contract(self):
        layout = page_layout({"ui": {"result": {"table": "invoices", "confidence": "scores"},
                                     "interaction": {"rows": "drafts", "cells": "doubts"}}})
        self.assertEqual(layout, {"table": "invoices", "confidence": "scores", "rows": "drafts", "keys": "doubts"})
        self.assertEqual(page_layout(None), {"table": "rows", "confidence": "confidence", "rows": "rows", "keys": "keys"})
        data = {"drafts": [{"row": 1, "values": {"vendor": "A"}}],
                "doubts": [{"key": "2:vendor", "confidence": 0.4, "file": 0}]}
        self.assertIn("drafts", page_cell_problems(data, 1, "drafts", ("doubts", "cells"))[0])

    def test_file_is_a_zero_based_index_of_the_submitted_images(self):
        cells = [{"row": 1, "field": "a", "confidence": 0.95, "file": 0}]
        self.assertEqual(page_cell_problems({"confidences": cells}, 1), [])
        one_based = [{"row": 1, "field": "a", "confidence": 0.95, "file": 1}]
        problems = page_cell_problems({"confidences": one_based}, 1)
        self.assertTrue(problems and "从 0 起" in problems[0], problems)
        # Interaction data uses the same cells (keys, cells).
        keys = [{"key": "1:a", "current": "x", "confidence": None, "file": 1}]
        self.assertTrue(page_cell_problems({"keys": keys}, 1))
        # Cells without a file default to row - 1; nothing to check.
        self.assertEqual(page_cell_problems({"confidences": [{"row": 1, "confidence": 0.5}]}, 1), [])
        self.assertEqual(page_cell_problems({"rows": [{"a": "x"}]}, 0), [])


if __name__ == "__main__":
    unittest.main()
