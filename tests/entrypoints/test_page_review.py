"""The standard page in a real browser: several files, several rows, files without rows.

The browser part needs `npm --prefix web ci` and a Playwright Chromium; without them it is
skipped and says so."""

import copy
import io
import os
import subprocess
import sys
import unittest
from pathlib import Path
from unittest.mock import Mock, patch

from PIL import Image

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "sdk/domain/lib/materials"))
import page_review
from inputs import Invalid, digest
from service_trial import ServiceClient, run_services


def browser():
    found = subprocess.run(
        ["node", "-p", "require('./node_modules/playwright').chromium.executablePath()"],
        cwd=ROOT / "web", capture_output=True, text=True, check=False)
    path = Path(found.stdout.strip() or "/missing")
    return path if found.returncode == 0 and path.is_file() else None


CHROMIUM = browser()


def picture(name, shade):
    import base64

    out = io.BytesIO()
    Image.new("RGB", (200, 120), (shade, 255, 255)).save(out, "PNG")
    data = out.getvalue()
    source = {"name": name, "sha256": digest(data), "content_base64": base64.b64encode(data).decode()}
    return source, {"kind": "input", "file_id": "id-" + name, "name": name, "revision": 1,
                    "sha256": source["sha256"], "media_type": "image/png"}


BOX = {"x": 0.1, "y": 0.2, "w": 0.3, "h": 0.2}


def cell(key, file, confidence, **extra):
    return {"key": key, "file": file, "confidence": confidence, "box": BOX, **extra}


class NotConfigured(unittest.TestCase):
    def test_the_trial_counts_the_cells_to_confirm_as_the_page_finds_them(self):
        described = {"ui": {"interaction": {"cells": "cells"}}}
        data = {"rows": [{"a": "1", "b": "2"}], "cells": [{"row": 0, "field": "a"}, {"row": 0, "field": "b"}],
                "keys": [{"key": "1:b", "current": "2"}]}
        row = {"interaction": {"interaction_id": "i", "role": "requester", "data": data}}
        seen = ServiceClient.observe(Mock(), row, {"expected": {"rows": data["rows"]}}, described,
                                     {"action": "confirm", "answer": {"values": {}}}, False)
        self.assertEqual((seen["cells"], seen["pending"]), (2, 1))

    def test_page_evidence_without_a_browser_is_not_verified_and_never_passed(self):
        service = {"id": "visits.read", "version": 1}
        business = {"id": "read", "services": [service]}
        manifest = {"id": "visits", "version": "1.0.0", "requires": {}, "services": [service], "businesses": [business]}
        plan = {"service": "visits.read", "version": 1, "business_id": "read", "page": "platform",
                "cases": [{"kind": "positive", "input": {}, "expected": {}}]}
        admin = Mock(spec=["call"])
        admin.call.side_effect = lambda op, **_: {
            "query.domain.active": {"domains": [{**manifest, "digest": "candidate"}]},
            "domain.project.create": {"id": "p"}}.get(op, {"digest": "candidate"})
        client = Mock()
        client.exercise.return_value = {"kind": "positive", "request_id": "r"}
        with patch("service_trial.ServiceClient", return_value=client), patch.dict(os.environ, {}, clear=True), \
                patch("service_scenarios.run_scenarios"):
            trial = run_services(admin, manifest, plan, "candidate", 1, None)["trial"]
        self.assertEqual((trial["page"]["status"], trial["page"]["passed"]), ("not_verified", False))
        for name in page_review.SETTINGS:
            self.assertIn(name, trial["page"]["reason"])

    def test_a_browser_that_does_not_start_is_a_dependency_failure(self):
        with self.assertRaises(Invalid) as caught, patch.dict(
                os.environ, dict.fromkeys(page_review.SETTINGS, "/missing")):
            page_review.review_form({"files": []}, {"input": {}}, {"id": "a", "version": 1})
        self.assertEqual(caught.exception.details["code"], "dependency_unavailable")


@unittest.skipUnless(CHROMIUM, "没有安装网页依赖或 Chromium，未核对真实页面")
class RealPage(unittest.TestCase):
    CONTRACT = {
        "id": "visits.read", "version": 1, "title": "登记表识别", "modes": ["interactive"],
        "min_files": 1, "max_files": 9,
        "input_schema": {"type": "object", "required": ["title"], "properties": {
            "title": {"type": "string"}, "copies": {"type": "integer"},
            "priority": {"type": "string", "enum": ["low", "high"]},
            "style": {"type": "string", "enum": ["plain", "full"], "default": "plain"}}},
        "ui": {"result": {"threshold": 0.6}, "interaction": {"rows": "entries", "cells": "doubts"}},
    }

    def setUp(self):
        settings = patch.dict(os.environ, {"DEVDESK_TRIAL_WEB_ROOT": str(ROOT / "web"),
                                           "DEVDESK_TRIAL_BROWSER_BIN": str(CHROMIUM)})
        settings.start()
        self.addCleanup(settings.stop)
        self.sources, inputs = zip(*(picture(f"{name}.png", shade) for name, shade in (("a", 10), ("b", 90), ("c", 200))))
        # Two rows from the first image, none from the second, one from the third.
        data = {
            "entries": [{"visitor": "Ann", "plate": "K1"}, {"visitor": "Bo", "plate": "K2"}, {"visitor": "Cy", "plate": "K3"}],
            "cells": [cell("1:visitor", 0, 0.9), cell("1:plate", 0, 0.9), cell("2:visitor", 0, 0.9),
                      cell("2:plate", 0, 0.4), cell("3:visitor", 2, 0.9), cell("3:plate", 2, None)],
            "doubts": [cell("2:plate", 0, 0.4, current="K2"), cell("3:plate", 2, None, current="K3")],
        }
        schema = {"type": "object", "properties": {"fixes": {"type": "object", "additionalProperties": {"type": "string"}}}}
        self.row = {"request_id": "r", "files": list(inputs), "interaction": {
            "interaction_id": "i", "revision": 1, "role": "requester", "actions": ["confirm"], "data": data, "schema": schema}}
        self.sample = {"input": {"title": "周一", "copies": 2}, "files": list(self.sources)}

    def test_rows_from_several_files_and_a_file_without_rows(self):
        view = page_review.review_page(self.row, self.sample, self.CONTRACT)
        self.assertEqual({k: view[k] for k in ("rows", "files", "files_without_rows", "pending", "read_only", "boxes",
                                               "edit_restored", "correction_only")},
                         {"rows": 3, "files": 3, "files_without_rows": 1, "pending": 2, "read_only": 4, "boxes": 6,
                          "edit_restored": True, "correction_only": True})

    def test_no_rows_at_all_and_a_single_row_are_shown(self):
        empty = copy.deepcopy(self.row)
        empty["interaction"]["data"] = {"entries": [], "cells": [], "doubts": []}
        self.assertEqual(page_review.review_page(empty, self.sample, self.CONTRACT)["rows"], 0)
        single = copy.deepcopy(self.row)
        data = single["interaction"]["data"]
        data["entries"], data["cells"], data["doubts"] = data["entries"][:1], data["cells"][:2], []
        view = page_review.review_page(single, self.sample, self.CONTRACT)
        self.assertEqual((view["pending"], view["boxes"], view["edit_restored"]), (0, 2, False))

    def test_all_cells_under_the_named_list_leave_the_doubts_in_keys(self):
        contract = copy.deepcopy(self.CONTRACT)
        contract["ui"]["interaction"]["cells"] = "cells"
        data = self.row["interaction"]["data"]
        data["keys"] = data.pop("doubts")
        for item in data["cells"]:
            row, field = item.pop("key").split(":")
            item.update(row=int(row) - 1, field=field)
        view = page_review.review_page(self.row, self.sample, contract)
        self.assertEqual({k: view[k] for k in ("rows", "pending", "read_only", "edit_restored")},
                         {"rows": 3, "pending": 2, "read_only": 4, "edit_restored": True})

    def test_a_doubt_the_page_cannot_edit_is_reported(self):
        self.row["interaction"]["data"]["doubts"].append({"row": 1, "field": "visitor", "confidence": 0.5, "file": 0})
        with self.assertRaisesRegex(Invalid, "可修改的格"):
            page_review.review_page(self.row, self.sample, self.CONTRACT)

    def test_the_form_sends_the_signed_input_and_leaves_optional_choices_unset(self):
        view = page_review.review_form(self.row, self.sample, self.CONTRACT)
        self.assertEqual((view["submitted"], view["fields"], view["unset_choices"]),
                         (True, ["title", "copies"], ["priority", "style"]))
        chosen = page_review.review_form(self.row, {**self.sample, "input": {"title": "周二", "priority": "high"}}, self.CONTRACT)
        self.assertEqual(chosen["unset_choices"], ["style"])

    def test_the_form_sends_signed_lists_and_objects(self):
        contract = {**self.CONTRACT, "input_schema": {"type": "object", "required": ["title", "people"], "properties": {
            "title": {"type": "string"},
            "people": {"type": "array", "items": {"type": "object", "properties": {"name": {"type": "string"}}}},
            "site": {"type": "object", "properties": {"code": {"type": "string"}}},
            "urgent": {"type": "boolean"}}}}
        signed = {"title": "周一", "people": [{"name": "甲"}, {"name": "乙"}], "site": {"code": "A1"}, "urgent": False}
        report = page_review.review_form(self.row, {**self.sample, "input": signed}, contract)
        self.assertEqual([report["submitted"], report["not_on_page"]], [True, []])
        self.assertEqual(sorted(report["fields"]), sorted(signed))

    def test_a_form_interaction_is_not_a_records_review(self):
        self.row["interaction"]["schema"] = {"type": "object", "properties": {"ok": {"type": "boolean"}}}
        self.assertIsNone(page_review.review_page(self.row, self.sample, self.CONTRACT))


if __name__ == "__main__":
    unittest.main()
