"""The platform scenarios of a service trial, against a stand-in Host whose package and whose
own behaviour can each be made wrong. `service_scenarios_host.py` runs the same code on a real one."""

import base64
import hashlib
import io
import itertools
import json
import sys
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

from openpyxl import Workbook
from PIL import Image

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "sdk/domain/lib/materials"))
import service_scenarios
from inputs import Invalid
from service_scenarios import SCENARIOS, TITLES, accepts, refused_by_service, run_scenarios

ID, KIND = "plant.read", "plant.sequence:1"
SOUND = ("recognize", "sheet", "save", "done")


def refuse(code):
    error = Invalid("试装服务调用未通过：" + code)
    error.refused = code
    raise error


class Host:
    """Carries one step out per look. `steps` is the package, `broken` what the platform does wrong."""

    def __init__(self, folder, steps=SOUND, broken=(), asks=False, reads_all_types=False, second=None):
        self.control, self.steps, self.broken = Path(folder) / "trial-control.json", list(steps), broken
        self.asks, self.reads_all_types, self.second = asks, reads_all_types, second
        self.numbers, self.requests, self.ids = {}, {}, itertools.count(1)

    def call(self, method, **params):
        if method == "domain.project.create":
            return {"id": f"p{next(self.ids)}"}
        if method == "query.domain.entities":
            count = self.numbers.get(params["project_id"], 0)
            rows = [{"type_ref": KIND, "id": "day", "revision": count, "data": {"last": count}}] if count else []
            return {"records": rows, "next_after": None}
        return {"digest": "z"}

    def asked(self):
        return json.loads(self.control.read_text()) if self.control.exists() else {}

    def advance(self, r):
        if r["status"] == "cancelling":
            r["status"] = "cancelled"
            r["files"] = [f for f in r["files"] if f["kind"] == "input" or "keeps_files" in self.broken]
        if r["status"] != "running":
            return
        r["revision"] += 1
        step, asked, project = r["steps"][0], self.asked(), r["project_id"]
        moments = {"save": ["write"], "done": ["delivery"], "finish": ["write", "delivery"]}.get(step, [])
        moment = asked.get("hold")
        if moment in moments:
            held = self.control.with_name(self.control.name + ".held")
            held.write_text(json.dumps({"request_id": r["request_id"], "moment": moment}))
            return
        away = {"file": "sheet", "recognize": "recognize"}.get(asked.get("fail"))
        if step == away:
            r["last_step_error"] = {"code": {"sheet": "storage"}.get(step, "dependency_unavailable"),
                                    "kind": "technical", "retryable": True, "message": "不可用"}
            return
        r["last_step_error"] = None
        if step == "recognize":
            if r["files"][0]["name"] == "other.jpg" and not self.reads_all_types:
                r.update(status="failed", error={"code": "domain_handler_rejected", "handler_code": "type", "message": "仅支持 PNG"})
                return
            r["trial_materials"].append({"operation": "recognize"})
        elif step == "ask" and r["interaction_mode"] == "interactive":
            r.update(status="waiting_interaction", interaction={"interaction_id": "i", "role": "requester", "revision": 1,
                                                                "actions": ["confirm"], "data": {}})
        elif step == "sheet":
            r["files"].append({"name": "a.xlsx", "kind": "intermediate", "file_id": r["request_id"] + "x", "revision": 1})
        elif step in ("save", "finish"):
            count = self.numbers.get(project, 0)
            if count and self.second:
                r.update(status="failed", error=self.second)
                return
            r["number"] = self.numbers[project] = count + 1
        if step in ("done", "finish"):
            for file in r["files"]:
                file["kind"] = "final" if file["kind"] == "intermediate" else file["kind"]
            r.update(status="completed", result={"sequence": r.get("number"), "rows": [1], "report": r["request_id"] + "x"})
        r["steps"].pop(0)


class Client:
    def __init__(self, host, target, scope, role="requester", subject=None):
        self.host, self.scope, self.subject = host, scope, subject or "test-" + role

    def find(self, request_id):
        r = self.host.requests[request_id]
        if r["subject"] != self.subject and "shares" not in self.host.broken:
            refuse("permission_denied")
        return r

    def call(self, method, **p):
        if method == "submit":
            name = f"r{next(self.host.ids)}"
            self.host.requests[name] = {
                "request_id": name, "project_id": self.scope["project_id"], "subject": self.subject, "status": "running",
                "revision": 0, "steps": list(self.host.steps), "files": [{"name": n, "kind": "input"} for n in p["files"]],
                "interaction_mode": p["interaction_mode"], "result": None, "error": None, "last_step_error": None, "trial_materials": []}
            return {"request_id": name}
        if method == "list_requests":
            mine = [r for r in self.host.requests.values() if r["project_id"] == self.scope["project_id"] and r["subject"] == self.subject]
            return {"items": mine}
        r = self.find(p["request_id"])
        if method == "get":
            self.host.advance(r)
        elif method == "files":
            return {"items": r["files"]}
        elif method == "cancel" and r["status"] in ("running", "waiting_interaction"):
            r["status"] = "cancelling" if "ignores_cancel" not in self.host.broken else r["status"]
            if self.host.broken and "undoes" in self.host.broken:
                self.host.numbers.pop(r["project_id"], None)
        elif method == "respond":
            if r["status"] != "waiting_interaction":
                refuse("interaction_closed")
            r["status"] = "running"
        return json.loads(json.dumps(r))

    def upload(self, sample):
        return sample["name"]

    def upload_bytes(self, name, content):
        return self.commit(*self.stage(name, content))

    def stage(self, name, content):
        return name, content

    def commit(self, name, content):
        if name == "disguised.png" and "takes_any_upload" not in self.host.broken:
            refuse("invalid_material")
        if content in (picture()[:n] for n in range(len(picture()))) and "takes_damaged" not in self.host.broken:
            refuse("invalid_material")
        return name

    def download(self, request_id, file, location=""):
        r = self.find(request_id)
        if file["file_id"] not in [f.get("file_id") for f in r["files"]] and "keeps_files" not in self.host.broken:
            refuse("permission_denied")
        if "loses_files" in self.host.broken:
            raise Invalid("下载内容与服务登记的文件不符", location)
        return book()

    def next_response(self, replies, task):
        return replies.pop(0)

    def answer(self, admin, request_id, task, response):
        self.call("respond", request_id=request_id)

    def collect(self, request_id, row, expected, capture):
        for key, value in expected.items():
            if row["result"][key] != value:
                raise Invalid(f"字段 {key} 期望 {value}，实际 {row['result'][key]}", key)

    def exercise(self, admin, sample, capture, timeout=None):
        mode = "interactive" if sample.get("responses") else "none"
        request_id = self.call("submit", files=[f["name"] for f in sample["files"]], interaction_mode=mode)["request_id"]
        while (row := self.call("get", request_id=request_id))["status"] in ("running", "waiting_interaction"):
            if row["status"] == "waiting_interaction":
                self.answer(admin, request_id, row["interaction"], None)
        if row["status"] != "completed":
            raise Invalid("服务未成功交付：状态 " + row["status"])
        self.collect(request_id, row, sample["expected"], capture)
        return {"request_id": request_id}


def book():
    out, made = io.BytesIO(), Workbook()
    made.active.title = "Slips"
    made.active.append(["Name"])
    made.active.append(["A"])
    made.save(out)
    return out.getvalue()


def picture(kind="PNG"):
    out = io.BytesIO()
    Image.new("RGB", (8, 8), "white").save(out, kind)
    return out.getvalue()


def material(name, content):
    return {"name": name, "content_base64": base64.b64encode(content).decode(), "sha256": hashlib.sha256(content).hexdigest()}


def plan(asks=False, files=("a.png",), sequence=1):
    responses = [{"role": "requester", "action": "confirm", "answer": {}}] if asks else []
    case = {"kind": "positive", "input": {"day": "2026-12-21"}, "files": [material(n, picture()) for n in files],
            "expected": {"sequence": sequence}, "responses": responses}
    row = {"operations": ["service.submit", *(["service.respond"] if asks else [])], "recognition": [{"operation": "recognize"}]}
    refusal = {**case, "kind": "negative", "expected": {}}
    return {"service": ID, "version": 1, "cases": [refusal, case]}, [{"operations": []}, row]


def manifest(**contract):
    service = {"id": ID, "version": 1, "modes": ["interactive", "none"], "max_files": 3,
               "materials": ["recognize", "sheet_write"], "ui": {"files": {"accept": ["image/png"]}},
               "operations": {"save": {"effect": "state_put", "fixed": {"type_ref": KIND}}}, **contract}
    return {"id": "plant", "services": [service]}


class Scenarios(unittest.TestCase):
    def run_on(self, declared=None, asks=False, planned=None, **behaviour):
        steps = behaviour.pop("steps", SOUND)
        if asks:
            steps = (steps[0], "ask", *steps[1:])
        verification, cases = planned or plan(asks)
        with tempfile.TemporaryDirectory() as folder, patch.object(service_scenarios, "ServiceClient", Client), \
                patch.object(service_scenarios.time, "sleep"):
            host = Host(folder, steps=steps, **behaviour)
            rows = run_scenarios(host, declared or manifest(), verification, "z", 1, cases)
            self.assertEqual(host.asked(), {}, "the Host is left as it was found")
        self.assertEqual([r["id"] for r in rows], list(SCENARIOS))
        return {r["id"]: r for r in rows}

    def failed(self, rows):
        return {name: row["owner"] for name, row in rows.items() if row["status"] == "failed"}

    def test_a_sound_package_on_a_sound_host_passes_everything_with_its_evidence(self):
        rows = self.run_on(asks=True)
        self.assertEqual({r["status"] for r in rows.values()}, {"passed"}, rows)
        before = rows["cancel_before_write"]
        self.assertEqual([r["role"] for r in before["requests"]], ["cancelled", "next"])
        self.assertEqual(before["requests"][1]["result"]["sequence"], 1)
        self.assertEqual((before["state"]["before"], before["state"]["after"]), ([], []))
        self.assertEqual(before["state"]["after_next"][0]["data"], {"last": 1})
        after = rows["cancel_before_delivery"]
        self.assertEqual(after["state"]["after"][0]["data"], {"last": 1})
        self.assertEqual(after["requests"][1]["result"]["sequence"], 2)
        for row in (before, after):
            (taken,) = [c for c in row["checks"] if c["check"] == "下一件的正式文件已由申请人下载并回读"]
            file = taken["observed"]["a.xlsx"]
            self.assertEqual((file["fields"], file["rows"]), (["report"], {"Slips": 2}))
            self.assertEqual(len(file["sha256"]), 64)
        self.assertTrue(any(c["check"] == "未交付的文件不能下载" for c in after["checks"]))
        self.assertEqual(rows["repeat"]["requests"][1]["result"]["sequence"], 2)
        self.assertEqual(rows["recognition_unavailable"]["requests"][0]["error"]["code"], "dependency_unavailable")
        self.assertEqual(rows["file_not_stored"]["requests"][0]["error"]["code"], "storage")
        self.assertIn("仅支持 PNG", rows["unaccepted_type"]["requests"][0]["error"]["message"])
        self.assertIn("待确认 service.respond", rows["other_subject"]["checks"][1]["observed"])

    def test_a_write_handed_over_with_the_completion_leaves_no_gap(self):
        rows = self.run_on(steps=("recognize", "sheet", "finish"))
        self.assertFalse(self.failed(rows), rows)
        for name in ("cancel_before_write", "cancel_before_delivery", "file_not_stored"):
            with self.subTest(name):
                self.assertEqual(rows[name]["state"]["after"], [])
                self.assertEqual(rows[name]["requests"][-1]["result"]["sequence"], 1)
                self.assertEqual(rows[name]["state"]["after_next"][0]["data"], {"last": 1})
        self.assertEqual(rows["repeat"]["requests"][1]["result"]["sequence"], 2)

    def test_what_the_contract_or_the_cases_do_not_reach_says_why(self):
        bare = manifest(operations={}, max_files=0, ui={}, materials=[])
        verification, cases = plan(files=())
        verification["cases"][1]["expected"] = {}
        cases[1].pop("recognition")
        rows = self.run_on(bare, planned=(verification, cases), steps=("done",))
        spared = {name for name, row in rows.items() if row["status"] == "not_applicable"}
        self.assertEqual(spared, set(SCENARIOS) - {"cancel_before_delivery", "other_subject"})
        self.assertTrue(all(rows[name]["reason"] for name in spared))
        self.assertFalse(self.failed(rows))
        verification["cases"].pop()
        rows = self.run_on(bare, planned=(verification, cases[:1]))
        self.assertEqual({r["status"] for r in rows.values()}, {"not_applicable"})

    def test_each_defect_of_a_package_is_its_own_finding(self):
        early = self.run_on(steps=("recognize", "save", "sheet", "done"))
        self.assertEqual(self.failed(early), {"file_not_stored": "delivery"})
        self.assertIn("先生成交付文件", early["file_not_stored"]["reason"])
        self.assertIn("sequence", early["file_not_stored"]["reason"])
        first = self.run_on(steps=("save", "recognize", "sheet", "done"))
        self.assertEqual(self.failed(first)["recognition_unavailable"], "delivery")
        self.assertEqual(self.failed(self.run_on(reads_all_types=True)), {"unaccepted_type": "delivery"})
        conflict = {"code": "revision_conflict", "message": "版本已变化"}
        self.assertEqual(self.failed(self.run_on(second=conflict))["repeat"], "delivery")

    def test_a_service_may_refuse_the_second_request(self):
        refusal = {"code": "domain_handler_rejected", "handler_code": "exists", "message": "该日已登记"}
        self.assertFalse(self.failed(self.run_on(second=refusal)))

    def test_each_defect_of_the_platform_is_never_the_packages(self):
        for broken, found in {
            "keeps_files": {"cancel_before_write", "cancel_before_delivery"},
            "shares": {"other_subject"},
            "takes_any_upload": {"disguised_upload"},
            "takes_damaged": {"damaged_upload"},
            "undoes": {"cancel_before_delivery"},
            "loses_files": {"cancel_before_write", "cancel_before_delivery"},
        }.items():
            with self.subTest(broken):
                failed = self.failed(self.run_on(broken=(broken,)))
                self.assertLessEqual(found, set(failed))
                self.assertIn("platform", {failed[name] for name in found})

    def test_a_trial_that_breaks_down_reaches_no_verdict(self):
        down = Invalid("识别引擎没有返回结果", code="dependency_unavailable")
        with patch.object(Client, "exercise", side_effect=down), self.assertRaises(Invalid) as caught:
            self.run_on()
        self.assertEqual(caught.exception.details["code"], "dependency_unavailable")

    def test_the_registry_the_documents_and_the_runner_name_the_same_scenarios(self):
        registry = json.loads((ROOT / "schemas/service-acceptance-rules.json").read_text())["trial_scenarios"]
        self.assertEqual({r["id"]: r["title"] for r in registry}, TITLES)
        self.assertEqual([r["id"] for r in registry], list(SCENARIOS))

    def test_a_damaged_picture_is_the_public_sample_cut_short(self):
        row = self.run_on()["damaged_upload"]
        damaged, whole = row["files"][0], picture()
        self.assertEqual((row["status"], damaged["name"]), ("passed", "a.png"))
        self.assertEqual(damaged["cut_from"], {"sha256": hashlib.sha256(whole).hexdigest(), "size": len(whole)})
        self.assertLess(damaged["size"], len(whole))
        self.assertEqual(row["requests"][0]["result"]["sequence"], 1, "the number was not used up")
        for kind in ("PNG", "JPEG"):
            whole = picture(kind)
            part = service_scenarios.cut(whole)
            self.assertTrue(whole.startswith(part) and 0 < len(part) < len(whole))

    def test_a_sample_that_is_no_picture_has_none_to_damage(self):
        verification, cases = plan()
        verification["cases"][1]["files"] = [material("a.xlsx", b"PK")]
        row = self.run_on(planned=(verification, cases))["damaged_upload"]
        self.assertEqual((row["status"], row["reason"]), ("not_applicable", "公开用例没有提交 PNG 或 JPEG 图片"))

    def test_accepted_types_are_read_in_every_written_form(self):
        for entries, media, suffix, held in [
            (["image/png"], "image/png", ".png", True), (["image/png"], "image/jpeg", ".jpg", False),
            (["image/*"], "image/jpeg", ".jpg", True), ([".JPEG"], "image/jpeg", ".jpg", True),
            (["png"], "image/png", ".png", True), ([".xlsx"], "application/pdf", ".pdf", False),
        ]:
            self.assertEqual(accepts(entries, media, suffix), held, entries)

    def test_only_a_refusal_of_the_service_counts_as_one(self):
        for error, held in [({"code": "domain_handler_rejected", "handler_code": "x"}, True), ({"code": "domain_service_rejected"}, True),
                            ({"code": "domain_handler_rejected"}, False), ({"code": "revision_conflict"}, False)]:
            self.assertEqual(refused_by_service({"status": "failed", "error": error}), held)
        self.assertFalse(refused_by_service({"status": "completed"}))


if __name__ == "__main__":
    unittest.main()
