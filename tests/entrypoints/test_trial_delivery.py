"""File proof unit tests. No running Host, credentials, or production packages."""

import json
import sys
import tempfile
import unittest
from contextlib import contextmanager
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import Mock, patch

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "sdk/domain/lib/materials"))
from inputs import Invalid, digest, refused_as_signed
from service_trial import (
    Patience, ServiceClient, keeps_state, outcome, page_cell_problems, page_layout, refused_code, run_services, stall_seconds,
    trial_mode,
)
from trial import service_host


class RefusedStepTests(unittest.TestCase):
    def test_a_refused_step_names_the_receipt_fields_the_handler_was_given(self):
        row = {"status": "failed", "error": {
            "code": "domain_handler_rejected", "message": "no size", "step": 1,
            "receipt_outline": {"size": ["number", "number"], "format": "text"},
        }}
        text = outcome(row, {"kind": "positive"})
        self.assertIn('"size": ["number", "number"]', text)
        del row["error"]["receipt_outline"]
        self.assertNotIn("回执", outcome(row, {"kind": "positive"}))


    def test_a_reason_asked_for_word_by_word_admits_no_addition(self):
        """The Host reads the same table in `release/service_trial.rs`."""
        table = json.loads((ROOT / "crates/host/src/domains/refusal_wording_cases.json").read_text())
        for row in table:
            self.assertEqual(refused_as_signed(row["message"], row["case"]), row["accept"], row)
        exact = table[1]
        row = {"status": "failed", "error": {"code": "domain_handler_rejected", "message": exact["message"]}}
        self.assertIn("须逐字等于 点检日期不是有效日期", outcome(row, {"kind": "negative", **exact["case"]}))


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

    def test_recognition_may_take_as_long_as_its_engine_calls(self):
        from limits import RECOGNIZE, call_seconds

        manifest = {"services": [{"id": "read", "version": 2, "materials": ["recognize"]}]}
        per_call = call_seconds(RECOGNIZE["images_per_call"], RECOGNIZE["regions_per_call"])
        one = stall_seconds(manifest, ("read", 2), 1)
        self.assertGreater(one, per_call)
        self.assertGreater(stall_seconds(manifest, ("read", 2), 3 * RECOGNIZE["images_per_call"]), 3 * per_call)
        self.assertLess(stall_seconds(manifest, ("read", 1), 1), one)

    def test_an_unavailable_dependency_is_neither_a_defect_nor_an_expected_refusal(self):
        self.row.update(status="failed", result=None, error={
            "code": "dependency_unavailable", "kind": "technical", "message": "识别引擎没有返回结果：连接被拒绝"})
        for kind in ("positive", "negative"):
            case = {"kind": kind, "input": self.row["input"], "expected": {}, "reason": "连接被拒绝"}
            with self.subTest(kind=kind), self.assertRaises(Invalid) as caught:
                self.client.exercise(None, case, None)
            self.assertEqual(caught.exception.details["code"], "dependency_unavailable")

    def test_a_hold_out_mismatch_does_not_disclose_its_values(self):
        case = {"kind": "holdout", "input": self.row["input"], "expected": {"total": 6}}
        with self.assertRaises(Invalid) as caught:
            self.client.exercise(None, case, None)
        self.assertIn("total", caught.exception.details["message"])
        self.assertNotIn("6", caught.exception.details["message"])

    def test_a_refused_hold_out_names_every_differing_field_and_how_many(self):
        """One name per run sent the implementer back once for each field."""
        self.row["result"] = {"total": 5, "state": "open", "lines": [{"code": "A1", "unit": "kg"}, {"code": "B2", "unit": "kg"}]}
        expected = {"total": 6117, "state": "closed", "owner": "someone",
                    "lines": [{"code": "Q9", "unit": "ton"}, {"code": "B2", "unit": "ton"}]}
        case = {"kind": "holdout", "input": self.row["input"], "expected": expected}
        with self.assertRaises(Invalid) as caught:
            self.client.exercise(None, case, None)
        message = caught.exception.details["message"]
        self.assertIn("4 个字段", message)
        for text in ("total", "state", "owner（结果没有这个字段）", "lines（code 1 格、unit 2 格）"):
            self.assertIn(text, message)
        for value in ("6117", "closed", "someone", "Q9", "ton", "open", "A1"):
            self.assertNotIn(value, message)

    def waiting(self, **changes):
        task = {"interaction_id": "i", "revision": 1, "data": {"rows": []}, "role": "requester",
                "actions": ["confirm"], **changes}
        return {**self.row, "status": "waiting_interaction", "files": [], "interaction": task}

    def resume_with(self, after):
        """A Host restart while the request waits; `after` is what it then reports."""
        states = iter([self.waiting(), after, self.row])
        self.row["files"] = []
        calls = []

        def call(op, **kwargs):
            calls.append(op)
            return {
                "describe": lambda: {"id": self.client.scope["service"], "modes": ["interactive"]},
                "submit": lambda: {"digest": "current", "request_id": "req"},
                "get": lambda: next(states),
                "respond": lambda: None,
            }[op]()

        self.client.call = call
        case = {"input": self.row["input"], "kind": "positive", "expected": {"total": 5},
                "responses": [{"role": "requester", "action": "confirm", "answer": {}}]}
        restart = Mock(return_value="restarted")
        return self.client.exercise("first", case, None, recover=restart), restart, calls

    def test_the_same_request_continues_after_a_restart_while_it_waits(self):
        evidence, restart, calls = self.resume_with(self.waiting())
        restart.assert_called_once_with()
        self.assertTrue(evidence["resumed_after_restart"])
        self.assertEqual(calls[-4:], ["submit", "get", "respond", "get"])

    def test_a_request_that_is_lost_or_asks_something_else_after_a_restart_fails(self):
        for after in (self.waiting(interaction_id="other"), self.waiting(data={"rows": [1]}), self.row):
            with self.assertRaisesRegex(Invalid, "重启后"):
                self.resume_with(after)

    def test_only_a_confirmation_without_changes_may_be_left_over(self):
        """The contract asks about unclear cells only, so a clear sheet asks nothing."""
        self.row["files"] = []
        plain = {"role": "requester", "action": "confirm", "answer": {"values": {}}}
        correction = {**plain, "answer": {"values": {"0:oil": "2cm"}}}

        def run(*responses):
            self.client.call = lambda op, **_: {
                "describe": {"id": self.client.scope["service"], "modes": ["interactive"]},
                "submit": {"digest": "current", "request_id": "req"}, "get": self.row}[op]
            case = {"input": self.row["input"], "kind": "positive", "expected": {"total": 5},
                    "responses": list(responses)}
            return self.client.exercise(None, case, None)

        evidence = run(plain)
        self.assertEqual(evidence["unasked"], 1)
        for responses in ([correction], [plain, correction]):
            with self.subTest(responses=responses), self.assertRaisesRegex(Invalid, "没有提问"):
                run(*responses)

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


class EndOfTheWait(unittest.TestCase):
    """The Host tries a step again for as long as its dependency is away."""

    def wait(self, row, seconds=5, expected=None):
        with patch("service_trial.time.monotonic", side_effect=iter(range(100))):
            patience = Patience(seconds, expected)
            for revision in range(20):
                patience.check({"status": "running", "revision": revision, **row}, "r")

    def test_a_request_that_moves_on_is_waited_for(self):
        self.wait({})

    def test_attempts_of_a_step_whose_dependency_is_away_are_no_progress(self):
        away = lambda code: {"last_step_error": {"code": code, "kind": "technical", "message": "引擎没有应答"}}
        for code, expected in [("dependency_unavailable", None), ("storage", None), ("storage", "storage"),
                               ("dependency_unavailable", "dependency_unavailable")]:
            with self.subTest(code=code, expected=expected), self.assertRaises(Invalid) as caught:
                self.wait(away(code), expected=expected)
            self.assertEqual(caught.exception.details["code"], code)

    def test_the_code_of_a_refused_call_is_kept(self):
        client = object.__new__(ServiceClient)
        client.scope, client.operations = {}, []
        client.request = lambda *_, **__: json.dumps({"error": {"message": "不可访问", "data": {"code": "permission_denied"}}})
        with self.assertRaisesRegex(Invalid, "不可访问") as caught:
            client.call("get", request_id="r")
        self.assertEqual(refused_code(caught.exception), "permission_denied")
        self.assertIsNone(refused_code(Invalid("别的问题")))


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
        with patch("service_trial.ServiceClient", return_value=client), patch("service_scenarios.run_scenarios"):
            return admin, run_services(admin, manifest, plan, "candidate", 1, None)["trial"]["cases"]

    def test_declared_writes_are_read_back_after_a_restart(self):
        admin, cases = self.run_trial({"save": {"kind": "command", "target": "t", "effect": "state_put"}})
        admin.restart.assert_called_once()
        self.assertTrue(cases[0]["restart_verified"])
        with self.assertRaisesRegex(Invalid, "重启后"):
            self.run_trial({"save": {"kind": "command", "target": "t", "effect": "state_put"}}, {"balance": 0})

    def test_a_trial_host_can_be_restarted_more_than_once(self):
        """One trial restarts while a request waits and again after it wrote its result."""
        @contextmanager
        def host(_binary, directory):
            yield SimpleNamespace(directory=directory)

        with patch("trial.isolated_host", host), service_host(Path("/host")) as first:
            second = first.restart()
            third = second.restart()
        self.assertEqual(len({id(first), id(second), id(third)}), 3)
        self.assertEqual({first.directory}, {second.directory, third.directory})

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

    def test_the_main_table_is_the_one_the_page_shows(self):
        """The same cases drive the page's own test (service-result.spec.ts)."""
        shared = json.loads((ROOT / "schemas/result-layout-cases.json").read_text("utf-8"))
        for case in shared["cases"]:
            with self.subTest(case["name"]):
                layout = page_layout(case, case.get("result"))
                self.assertEqual(layout["table"], case["table"])
                self.assertEqual(layout["confidence"], case["confidence"] or "confidence")

    def test_lists_without_a_name_are_found_by_their_shape(self):
        listed = lambda *names: {"type": "array", "items": {"type": "object", "properties": dict.fromkeys(names, {})}}
        schema = {"properties": {"confidences": listed("row", "field", "confidence", "box"),
                                 "readings": listed("row", "values"), "status": {"type": "string"}}}
        layout = page_layout({"output_schema": schema})
        self.assertEqual((layout["table"], layout["confidence"]), ("readings", "confidences"))
        # A stated name wins when the result has such a field.
        named = {"output_schema": {"properties": {**schema["properties"], "scores": listed("field", "value")}}, "ui": {"result": {"table": "readings", "confidence": "scores"}}}
        self.assertEqual(page_layout(named)["confidence"], "scores")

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


class SignedWorkbook(unittest.TestCase):
    """The delivered file is judged by the signed cells, not by its writer."""

    SIGNED = {"sheets": [{"name": "明细", "columns": ["品名", "数量", "日期"], "start": "B2",
                          "rows": [["螺栓", 3, {"date": "2026-01-02"}], ["垫片", None, None]]}]}

    def book(self, change=None):
        from datetime import datetime
        from io import BytesIO
        from openpyxl import Workbook

        book = Workbook()
        sheet = book.active
        sheet.title = "明细"
        rows = [["品名", "数量", "日期"], ["螺栓", 3, datetime(2026, 1, 2)], ["垫片", None, None]]
        for y, row in enumerate(rows, 2):
            for x, value in enumerate(row, 2):
                sheet.cell(y, x, value)
        if change:
            change(sheet)
        out = BytesIO()
        book.save(out)
        return out.getvalue()

    def test_shared_first_workbook_source_vectors_match(self):
        from service_trial import same_first_sample

        vectors = json.loads((ROOT / "tests/fixtures/signed-workbook-sources.json").read_text())
        for case in vectors["cases"]:
            with self.subTest(case=case["name"]):
                first = {"input": {"n": 1}, "files": [vectors["uploads"][i] for i in case["first"]]}
                positive = {"kind": "positive", "input": {"n": 2 if case.get("other_input") else 1},
                            "files": [vectors["uploads"][i] for i in case["positive"]]}
                if case.get("entry"):
                    positive["entry"] = {"service": "elsewhere"}
                if case.get("legacy"):
                    first["file_sha256"] = [vectors["uploads"][1]["sha256"]]
                self.assertEqual(same_first_sample(first, positive, vectors["service"]), case["matches"])

    def test_signed_bytes_bind_independent_generation_trial_and_first_download(self):
        from office import workbook
        from workbook_check import verify_signed

        panes = {"sheets": [{"name": "Stock", "columns": ["Bin", "Count"], "rows": [["B7", 7]]}]}
        params = {"sheets": [{**panes["sheets"][0], "number_formats": [None, "0.0"]}]}
        sealed, generated = workbook(params)
        self.assertEqual(sealed["sha256"], digest(generated))
        self.assertEqual(digest(workbook(params)[1]), sealed["sha256"])

        def service_output(original, number_format):
            bin_name, count = original.decode().split(",")
            return workbook({"sheets": [{"name": "Stock", "columns": ["Bin", "Count"],
                             "rows": [[bin_name, int(count)]],
                             "number_formats": [None, number_format]}]})[1]

        def retrieve(role, number_format):
            original = b"B7,7"
            output = service_output(original, number_format)
            request_id, file_id = f"{role}-request", f"{role}-output"
            client = ServiceClient.__new__(ServiceClient)
            client.scope = {"project_id": "synthetic", "service": "synthetic.stock", "version": 1}
            client.operations = []
            file = {"kind": "final", "file_id": file_id, "name": "stock.xlsx",
                    "revision": 1, "size": len(output), "sha256": digest(output)}

            def read(path):
                self.assertIn(f"request_id={request_id}", path)
                self.assertIn(f"file_id={file_id}", path)
                self.assertIn("revision=1", path)
                return output

            client.request = read
            return client, request_id, {"result": {"report": file_id}, "files": [file]}, output

        def h2(number_format):
            client, request_id, row, output = retrieve("public-positive", number_format)
            with tempfile.TemporaryDirectory() as capture:
                observed = client.collect(request_id, row, {"report": {"$workbook": panes}},
                                          Path(capture), workbook_digests={"report": sealed["sha256"]})
                self.assertEqual(observed, {"report": {"$workbook": panes}})
                self.assertEqual((Path(capture) / digest(output)).read_bytes(), output)
            self.assertEqual(row["workbook_products"]["report"]["sha256"], sealed["sha256"])
            return output

        def pilot(number_format):
            client, request_id, row, output = retrieve("first-order", number_format)
            verified = client.collect(request_id, row, {"report": {"$sha256": sealed["sha256"]}}, None)
            self.assertEqual(verified["report"]["sha256"], sealed["sha256"])
            self.assertEqual(verify_signed(output, "stock.xlsx", panes), 4)
            return output

        positive, first = h2("0.0"), pilot("0.0")
        for data in [generated, positive, first]:
            self.assertEqual(verify_signed(data, "stock.xlsx", panes), 4)
            self.assertEqual(digest(data), sealed["sha256"])

        changed = service_output(b"B7,7", "0.00")
        self.assertEqual(verify_signed(changed, "stock.xlsx", panes), 4)
        self.assertNotEqual(digest(changed), sealed["sha256"])
        with self.assertRaisesRegex(Invalid, "H2.*摘要"):
            h2("0.00")
        with self.assertRaisesRegex(Invalid, "report"):
            pilot("0.00")

    def test_equal_cells_pass_and_every_kind_of_difference_is_found(self):
        from workbook_check import verify_signed

        self.assertEqual(verify_signed(self.book(), "a.xlsx", self.SIGNED), 9)
        put = lambda place, value: lambda sheet: sheet.__setitem__(place, value)
        for reason, change in {
            "列顺序": lambda s: (put("B2", "数量")(s), put("C2", "品名")(s)),
            "C3": put("C3", "3"),
            "数值 4": put("C3", 4),
            "公式": put("C3", "=1+2"),
            "多 1 行": put("B5", "多出"),
            "空": put("B4", None),
            "多出未签署的列": put("E2", "备注"),
        }.items():
            with self.subTest(reason=reason), self.assertRaisesRegex(Invalid, reason):
                verify_signed(self.book(change), "a.xlsx", self.SIGNED)
        with self.assertRaises(Invalid) as caught:
            verify_signed(self.book(put("C3", 4)), "a.xlsx", self.SIGNED, reveal=False)
        self.assertNotIn("4", caught.exception.details["message"].split("!C3")[1])

    def test_a_public_case_shows_its_differences_and_a_holdout_only_where_they_are(self):
        from workbook_check import verify_signed

        def change(sheet):
            sheet["C3"], sheet["B4"] = 4, "垫圈"

        with self.assertRaisesRegex(Invalid, "有 2 格与签署不同：明细!C3 .*；明细!B4 "):
            verify_signed(self.book(change), "a.xlsx", self.SIGNED)
        with self.assertRaises(Invalid) as places:
            verify_signed(self.book(change), "a.xlsx", self.SIGNED, reveal=False)
        self.assertRegex(str(places.exception), "有 2 格与签署不同：明细!C3；明细!B4$")

        client = ServiceClient.__new__(ServiceClient)
        client.download = lambda *args: self.book(change)
        final = {"kind": "final", "file_id": "f", "sha256": "s", "name": "a.xlsx"}
        result = {"result": {"count": 1, "report": "f"}, "files": [final]}
        expected = {"count": 2, "missing": True, "report": {"$workbook": self.SIGNED}}
        with self.assertRaises(Invalid) as all_of_them:
            client.collect("r", result, expected, None)
        for text in ("字段 count", "missing", "明细!C3", "明细!B4"):
            self.assertIn(text, str(all_of_them.exception))
        hidden = {}
        client.collect("r", result, expected, None, differing=hidden)
        self.assertEqual(sorted(hidden), ["count", "missing", "report"])
        self.assertNotIn("垫圈", str(hidden))

    def test_a_field_that_stands_for_a_file_says_what_it_holds_and_what_it_must_hold(self):
        client = ServiceClient.__new__(ServiceClient)
        final = {"kind": "final", "file_id": "f-1", "sha256": "s", "name": "daily-01.xlsx"}
        for signed in ({"$workbook": self.SIGNED}, {"$sha256": "s"}):
            for held, says in (("daily-01.xlsx", "daily-01.xlsx"), (None, "没有这个字段")):
                values = {"count": 1, **({"report": held} if held else {})}
                files = [final] if held else [final, {**final, "file_id": "f-2"}]
                with self.subTest(signed=list(signed), held=held), self.assertRaises(Invalid) as caught:
                    client.collect("r", {"result": values, "files": files}, {"count": 2, "report": signed}, None)
                text = str(caught.exception)
                # The other difference is told in the same run, not in the next one.
                for part in ("report", says, "f-1", "file_id", "字段 count"):
                    self.assertIn(part, text)
        with self.assertRaisesRegex(Invalid, "没有交付正式文件"):
            client.collect("r", {"result": {"report": "x"}, "files": []}, {"report": {"$workbook": self.SIGNED}}, None)

    def test_a_workbook_may_repeat_the_signed_table_under_shown_names(self):
        from workbook_check import follows_table

        rows = [{"item": "螺栓", "count": 3}, {"item": "垫片", "count": None}]
        labels = {"item": "品名", "count": "数量"}
        self.assertEqual(follows_table(self.book(), "a.xlsx", rows, labels), {"columns": ["count", "item"], "same": True})
        self.assertFalse(follows_table(self.book(), "a.xlsx", rows[::-1], labels)["same"])
        self.assertIsNone(follows_table(self.book(), "a.xlsx", [{"other": 1}], {}))


class QualityPolicy(unittest.TestCase):
    """Hold-out cells the service is uncertain about are measured, all else is exact."""

    UI = {"ui": {"result": {"table": "lines", "confidence": "scores", "threshold": 0.6},
                 "interaction": {"cells": "doubts"}}}
    SIGNED = {"lines": [{"code": "A1", "weight": 2, "unit": "kg"}, {"code": "B2", "weight": 5, "unit": "kg"}]}

    def measure(self, lines, low=(), asked=(), **result):
        from quality import evaluate

        scores = [{"row": r, "field": f, "confidence": 0.5 if (r, f) in low else 0.95}
                  for r in range(1, len(lines) + 1) for f in ("code", "weight")]
        found = evaluate(self.SIGNED, {"lines": lines, "scores": scores, **result}, self.UI, list(asked))
        return found["fields"], found["matched"], found["unflagged_errors"]

    def test_matched_flagged_and_silent_errors(self):
        first, second = self.SIGNED["lines"]
        wrong = {**second, "code": "82"}
        self.assertEqual(self.measure([first, second]), (4, 4, 0))
        self.assertEqual(self.measure([first, wrong]), (4, 3, 1))
        self.assertEqual(self.measure([first, wrong], low=[(2, "code")]), (4, 3, 0))
        self.assertEqual(self.measure([first, {**wrong, "unsure": ["code"]}]), (4, 3, 0))
        self.assertEqual(self.measure([first, wrong], pending=[{"row": 2, "field": "code"}]), (4, 3, 0))
        self.assertEqual(self.measure([first, wrong], asked=[{"doubts": [{"key": "2:code"}]}]), (4, 3, 0))
        # The flag must be on the wrong cell, and a number is not its text.
        self.assertEqual(self.measure([first, wrong], low=[(1, "code")]), (4, 3, 1))
        self.assertEqual(self.measure([first, {**second, "weight": "5"}]), (4, 3, 1))

    def test_a_confidence_list_of_any_name_is_measured(self):
        """One misread cell of sixteen, reported with its confidence under a name
        only the signed schema gives, once refused a delivery outright."""
        from quality import evaluate

        cell = {"type": "object", "properties": {"row": {}, "field": {}, "confidence": {}}}
        described = {"output_schema": {"properties": {
            "rows": {"type": "array", "items": {"type": "object", "properties": {"row": {}, "values": {}}}},
            "confidences": {"type": "array", "items": cell}}}}
        result = {"rows": [{"row": 0, "values": {"a": "1", "b": "8"}}],
                  "confidences": [{"row": 0, "field": f, "confidence": 0.9} for f in "ab"]}
        signed = {"rows": [{"row": 0, "values": {"a": "1", "b": "3"}}]}
        self.assertEqual(evaluate(signed, result, described, []), {"fields": 2, "matched": 1, "unflagged_errors": 1})

    def test_missing_and_extra_rows_count_every_field_as_a_silent_error(self):
        first, second = self.SIGNED["lines"]
        self.assertEqual(self.measure([second]), (4, 2, 2))
        self.assertEqual(self.measure([first, {"code": "X", "weight": 0, "unit": "kg"}, second]), (6, 4, 2))
        self.assertEqual(self.measure([])[1], 0)

    def test_a_certain_cell_must_be_equal(self):
        first, second = self.SIGNED["lines"]
        with self.assertRaisesRegex(Invalid, "1 个字段.*unit（2 格"):
            self.measure([{**first, "unit": "g"}, {**second, "unit": "g"}])

    def test_rows_that_number_themselves_from_zero(self):
        from quality import evaluate

        signed = {"rows": [{"row": 0, "values": {"code": "A"}}]}
        result = {"rows": [{"row": 0, "values": {"code": "B"}}],
                  "confidence": [{"row": 0, "field": "code", "confidence": None}]}
        self.assertEqual(evaluate(signed, result, {}, []), {"fields": 1, "matched": 0, "unflagged_errors": 0})

    def test_the_signed_limits_decide_over_all_cases(self):
        from quality import summary

        policy = {"min_samples": 2, "min_field_accuracy": 0.75, "max_unflagged_errors": 1}
        good = {"fields": 4, "matched": 4, "unflagged_errors": 0}
        half = {"fields": 4, "matched": 2, "unflagged_errors": 1}
        total = summary(policy, [good, half])
        self.assertEqual((total["samples"], total["fields"], total["matched"], total["accuracy"]), (2, 8, 6, 0.75))
        self.assertTrue(total["passed"])
        self.assertFalse(summary(policy, [good])["passed"])
        self.assertFalse(summary(policy, [half, half])["passed"])
        self.assertFalse(summary({**policy, "max_unflagged_errors": 0}, [good, half])["passed"])
        nothing = summary(policy, [{"fields": 0, "matched": 0, "unflagged_errors": 0}] * 2)
        self.assertEqual((nothing["accuracy"], nothing["passed"]), (None, False))

    def trial(self, policy, kind):
        client = object.__new__(ServiceClient)
        client.target, client.origin = "candidate", "http://trial"
        client.scope = {"service": "goods.read", "version": 1, "project_id": "p"}
        row = {"status": "completed", "digest": "candidate", "input": {}, "files": [], "result": {
            "lines": [{"code": "A7"}], "scores": [{"row": 1, "field": "code", "confidence": 0.9}]}}
        client.call = lambda op, **_: {
            "describe": {"id": "goods.read", **self.UI},
            "submit": {"digest": "candidate", "request_id": "r"}, "get": row}[op]
        service = {"id": "goods.read", "version": 1}
        manifest = {"id": "goods", "version": "1.0.0", "requires": {}, "services": [service],
                    "businesses": [{"id": "read", "services": [service]}]}
        plan = {**{"service": "goods.read", "version": 1, "business_id": "read"},
                **({"quality_policy": policy} if policy else {}),
                "cases": [{"kind": kind, "input": {}, "expected": {"lines": [{"code": "A1"}]}}]}
        admin = Mock(spec=["call"])
        admin.call.side_effect = lambda op, **_: {"id": "p"} if op == "domain.project.create" else {"digest": "candidate"}
        with patch("service_trial.ServiceClient", return_value=client):
            return run_services(admin, manifest, plan, "candidate", 1, None)["trial"]

    def test_only_hold_out_cases_are_measured_and_only_with_a_policy(self):
        policy = {"min_samples": 1, "min_field_accuracy": 0, "max_unflagged_errors": 1}
        result = self.trial(policy, "holdout")
        self.assertEqual(result["quality"], {"policy": policy, "samples": 1, "fields": 1, "matched": 0,
                                             "accuracy": 0.0, "unflagged_errors": 1, "passed": True})
        self.assertFalse(self.trial({**policy, "max_unflagged_errors": 0}, "holdout")["passed"])
        for kind, given in (("positive", policy), ("holdout", None)):
            with self.subTest(kind=kind), self.assertRaisesRegex(Invalid, "lines"):
                self.trial(given, kind)


if __name__ == "__main__":
    unittest.main()
