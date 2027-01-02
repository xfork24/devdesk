"""Exercise the SDK trial wire boundary with synthetic bytes and no Host."""
import base64
import hashlib
import json
import sys
import unittest
from copy import deepcopy
from contextlib import contextmanager
from http.client import IncompleteRead
from io import BytesIO
from pathlib import Path
from tempfile import TemporaryDirectory
from types import ModuleType, SimpleNamespace
from unittest.mock import Mock, patch
from urllib.error import HTTPError
from urllib.parse import parse_qs, urlsplit


def unavailable(*args, **kwargs):
    raise RuntimeError("office decoders belong to the maintained workbook specialist run")


def decoder_dependencies():
    """Import the SDK without installing the optional document decoding stack."""
    substitutes = {
        "defusedxml": {"ElementTree": SimpleNamespace()},
        "PIL": {"Image": SimpleNamespace()},
        "openpyxl": {"load_workbook": unavailable},
        "openpyxl.utils": {},
        "openpyxl.utils.cell": {"coordinate_to_tuple": unavailable},
    }
    for name, symbols in substitutes.items():
        module = ModuleType(name)
        module.__dict__.update(symbols)
        yield name, module


# The production SDK imports its components as script modules.
MATERIALS = Path(__file__).resolve().parents[3] / "sdk/domain/lib/materials"
with patch.object(sys, "path", [str(MATERIALS), *sys.path]):
    with patch.dict(sys.modules, dict(decoder_dependencies())):
        import service_scenarios
        import service_trial
        from inputs import Invalid


def sha(data):
    return hashlib.sha256(data).hexdigest()


def original(identity, content):
    return {
        "material_id": identity,
        "name": "readings.csv",
        "sha256": sha(content),
        "content_base64": base64.b64encode(content).decode("ascii"),
    }


def output_bytes(workbook, number_format):
    # A synthetic codec at the SDK's workbook reader boundary. Byte format
    # changes are visible to SHA-256, while the signed cells are unchanged.
    return json.dumps({"sheets": workbook["sheets"], "format": number_format},
                      sort_keys=True).encode("utf-8")


class TrialPort:
    """Scripted service transport, with disjoint uploads and final downloads."""

    project = "synthetic-trial-project"
    candidate = sha(b"synthetic-candidate")

    def __init__(self, service, row_builder):
        self.service = service
        self.row_builder = row_builder
        self.uploads = {}
        self.rows = {}
        self.downloads = []
        self.requests = {}
        self.admin = SimpleNamespace(origin="http://unused.invalid", call=self.admin_call)

    def admin_call(self, method, **kwargs):
        return {
            "domain.project.create": {"id": self.project},
            "service.publish": {"digest": self.candidate},
            "service.grant": {"token": "synthetic-grant-for-fixture"},
        }[method]

    def upload(self, client, name, content):
        file_id = f"input-{len(self.uploads) + 1}"
        self.uploads[file_id] = content
        return file_id

    def call(self, client, method, **params):
        if method == "describe":
            return self.service
        if method == "submit":
            key = params["request_key"]
            if key not in self.requests:
                request_id = f"request-{len(self.rows) + 1}"
                uploaded = [self.uploads[file_id] for file_id in params["files"]]
                products, result = self.row_builder(params["input"], uploaded)
                files = [
                    {"file_id": file_id, "name": "report.xlsx", "revision": 1,
                     "kind": "final", "size": len(data), "sha256": sha(data)}
                    for file_id, data in products.items()
                ]
                files += [
                    {"file_id": file_id, "kind": "input", "sha256": sha(self.uploads[file_id])}
                    for file_id in params["files"]
                ]
                self.rows[request_id] = (products, {
                    "status": "completed", "digest": self.candidate,
                    "input": params["input"], "result": result, "files": files,
                })
                self.requests[key] = request_id
            return {"request_id": self.requests[key], "digest": self.candidate}
        if method == "get":
            return deepcopy(self.rows[params["request_id"]][1])
        raise RuntimeError(f"unexpected fixture operation: {method}")

    def download(self, client, path):
        url = urlsplit(path)
        if url.path != "/service/file":
            raise RuntimeError(f"unexpected test transport path {url.path}")
        query = {key: values[0] for key, values in parse_qs(url.query).items()}
        identity = (query["request_id"], query["file_id"], query["revision"])
        self.downloads.append(identity)
        return self.rows[identity[0]][0][identity[1]]


    @contextmanager
    def connected(self):
        with (
            patch.dict(sys.modules, {"service_scenarios": service_scenarios}),
            patch.object(service_scenarios, "run_scenarios", return_value=[]),
            patch.object(service_trial.ServiceClient, "upload_bytes",
                         lambda c, *args: self.upload(c, *args)),
            patch.object(service_trial.ServiceClient, "call", lambda c, *args, **kw: self.call(c, *args, **kw)),
            patch.object(service_trial.ServiceClient, "request", lambda c, path: self.download(c, path)),
            patch.object(service_trial, "verify_signed", read_synthetic_cells),
        ):
            yield


def read_synthetic_cells(data, _name, signed, *, reveal=True):
    sheets = json.loads(data)["sheets"]
    if json.dumps(sheets, sort_keys=True) != json.dumps(signed["sheets"], sort_keys=True):
        raise Invalid("合成工作簿的签署单元格不符", "report")
    return sum(len(sheet["columns"]) * (1 + len(sheet["rows"])) for sheet in sheets)


class SignedWorkbookTrial(unittest.TestCase):
    def two_workbook_downloads(self, fault=None):
        service = {"id": "synthetic.dispatch", "version": 1, "min_files": 1, "max_files": 1}
        attachment = original("dispatch-data", b"dock,7")
        cells = {"sheets": [{"name": "Dispatch", "columns": ["Count"], "rows": [[7]]}]}
        intended = output_bytes(cells, "0.0")
        alternate = output_bytes(cells, "0.00")
        planned = {"input": {"dock": 2}, "files": [attachment]}
        case = {"kind": "positive", **planned, "expected": {
            "z_manifest": {"$workbook": cells}, "a_summary": {"$workbook": cells},
        }}
        first = {**planned, "expected": {
            field: {"$sha256": sha(intended)} for field in case["expected"]
        }, "workbook_sources": {
            field: {"kind": "generated"} for field in case["expected"]
        }}

        def handler(inputs, files):
            self.assertEqual(inputs, planned["input"])
            self.assertEqual(files, [b"dock,7"])
            return (
                {"manifest": intended, "summary": alternate if fault else intended},
                {"z_manifest": "manifest", "a_summary": "summary"},
            )

        port = TrialPort(service, handler)
        scope = {"project_id": port.project, "service": service["id"], "version": service["version"]}
        client = service_trial.ServiceClient(port.admin, port.candidate, scope)
        real_request = service_trial.ServiceClient.request
        decoded = []

        def open_download(request, timeout):
            self.assertEqual(urlsplit(request.full_url).path, "/service/file")
            data = port.download(client, request.full_url)
            if port.downloads[-1][1] == "manifest":
                if fault == "transport":
                    raise HTTPError(request.full_url, 503, "Synthetic download unavailable", {}, None)
                if fault == "bytes":
                    data = data.replace(b"0.0", b"0.1")
                if isinstance(fault, (TimeoutError, IncompleteRead)):
                    response = BytesIO(data)
                    response.read = Mock(side_effect=fault)
                    return response
            return BytesIO(data)

        def verify(data, *args, **kwargs):
            decoded.append(data)
            return read_synthetic_cells(data, *args, **kwargs)

        with port.connected():
            with (
                patch.object(service_trial.ServiceClient, "request", real_request),
                patch.object(client, "opener", SimpleNamespace(open=open_download)),
                patch.object(service_trial, "verify_signed", verify),
            ):
                if fault is None:
                    result = client.exercise(port.admin, case, None, first)
                    self.assertEqual(result["actual"], case["expected"])
                else:
                    with self.assertRaises(Invalid) as refused:
                        try:
                            client.exercise(port.admin, case, None, first)
                        except (TimeoutError, IncompleteRead) as error:
                            self.fail(
                                f"{type(error).__name__} escaped field-level handling. "
                                f"Expected an ordered refusal after checking both workbooks. "
                                f"Downloads: {port.downloads!r}"
                            )
                    details = refused.exception.details
                    self.assertEqual([file for _, file, _ in port.downloads], ["manifest", "summary"])
                    self.assertEqual(decoded, [alternate], "the summary must still be checked cell by cell")
                    self.assertEqual(details["location"], "z_manifest")
                    self.assertRegex(details["message"], r"(?s)z_manifest.*a_summary.*摘要.*签署")
                    self.assertRegex(details["message"].split("a_summary")[0], "下载|取件")
        self.assertEqual(port.downloads, [("request-1", "manifest", "1"), ("request-1", "summary", "1")])

    def test_two_workbooks_with_valid_downloads_are_accepted(self):
        self.two_workbook_downloads()

    def test_download_error_does_not_hide_the_next_workbook_digest_mismatch(self):
        self.two_workbook_downloads("transport")

    def test_corrupt_download_does_not_hide_the_next_workbook_digest_mismatch(self):
        self.two_workbook_downloads("bytes")

    def test_response_read_timeout_does_not_hide_the_next_workbook_digest_mismatch(self):
        self.two_workbook_downloads(TimeoutError("synthetic response body read timed out"))

    def test_incomplete_response_does_not_hide_the_next_workbook_digest_mismatch(self):
        self.two_workbook_downloads(IncompleteRead(b"partial workbook body", 32))

    def test_attached_workbook_accepts_unasked_confirmation_but_rejects_unused_correction(self):
        service = {"id": "synthetic.dispatch", "version": 1, "min_files": 1,
                   "max_files": 1, "modes": ["interactive"]}
        data = b"dock,7"
        cells = {"sheets": [{"name": "Dispatch", "columns": ["Count"], "rows": [[7]]}]}
        confirmation = {"role": "requester", "action": "confirm", "answer": {"values": {}}}
        correction = {**confirmation, "answer": {"values": {"0:count": 8}}}
        case = {"kind": "positive", "input": {"dock": 2},
                "files": [original("dispatch-data", data)],
                "expected": {"report": {"$workbook": cells}}, "responses": [confirmation]}

        def handler(inputs, files):
            self.assertEqual(inputs, case["input"])
            self.assertEqual(files, [data])
            return {"dispatch-file": output_bytes(cells, "0.0")}, {"report": "dispatch-file"}

        port, records, error = self.run_trial(service, None, [case], handler)
        self.assertIsNone(error)
        self.assertEqual(records[0]["unasked"], 1)
        self.assertEqual(records[0]["actual"], case["expected"])
        self.assertEqual(port.downloads, [(records[0]["request_id"], "dispatch-file", "1")])

        changed = {**case, "responses": [confirmation, correction]}
        port, records, error = self.run_trial(service, None, [changed], handler)
        self.assertIsNone(records)
        self.assertIn("更正没有用到", error["message"])
        self.assertEqual(port.downloads, [])

    def run_trial(self, service, first, cases, builder, capture=None):
        manifest = {
            "id": "synthetic", "version": "1.0.0", "requires": {}, "services": [service],
            "businesses": [{"id": "inspection", "services": [
                {"id": service["id"], "version": service["version"]},
            ]}],
        }
        plan = {
            "service": service["id"], "version": service["version"],
            "business_id": "inspection", "first": first, "cases": cases,
        }
        port = TrialPort(service, builder)
        with port.connected():
            try:
                report = service_trial.run_services(port.admin, manifest, plan, port.candidate, 1, capture)
            except Invalid as error:
                return port, None, error.details
        return port, report["trial"]["cases"], None

    def test_dynamic_attached_trial_carries_downloaded_proof_into_a_new_sdk_request(self):
        raw = b"valve-4,7"
        attachment = original("calibration-data", raw)
        service = {"id": "synthetic.calibration", "version": 2, "min_files": 1, "max_files": 1}
        panes = {"sheets": [{"name": "Calibration", "columns": ["Unit", "Reading"],
                             "rows": [["valve-4", 7]]}]}
        plan = {"input": {"unit": "valve-4"}, "files": [attachment], "expected": {"count": 1}}
        selected = {"kind": "positive", **plan,
                    "expected": {**plan["expected"], "report": {"$workbook": panes}}}
        comparison = deepcopy(selected)
        first = {**plan, "workbook_sources": {"report": {
            "kind": "trial", "case_index": 1, "service": service["id"], "version": service["version"],
        }}}
        number_format = "0.0"

        def handler(inputs, files):
            self.assertEqual(files, [raw])
            unit, value = files[0].decode().split(",")
            self.assertEqual(inputs, {"unit": unit})
            book = deepcopy(panes)
            book["sheets"][0]["rows"] = [[unit, int(value)]]
            data = output_bytes(book, number_format)
            return {"calibration-report": data}, {"report": "calibration-report", "count": 1}

        with TemporaryDirectory() as tmp:
            capture = Path(tmp)
            port, records, error = self.run_trial(service, first, [comparison, selected], handler, capture)
            self.assertIsNone(error, "a dynamic declaration needs no download receipt before the SDK trial")
            control, proof = records
            self.assertFalse(control.get("first_files"), "the other public case is not the signed source")
            self.assertEqual(control["actual"], selected["expected"])
            self.assertEqual(proof["actual"], selected["expected"])
            self.assertEqual(proof["input_sha256"], [sha(raw)])
            self.assertEqual((proof["service"], proof["version"], proof["digest"], proof["project"]),
                             (service["id"], service["version"], port.candidate, port.project))
            self.assertIn("service.file", proof["operations"])
            product = proof["workbook_products"]["report"]
            downloaded = (capture / product["sha256"]).read_bytes()
            observed = sha(downloaded)
            self.assertEqual(proof["first_files"], {"report": observed})
            self.assertNotEqual(control["request_id"], proof["request_id"])
            control_file = port.rows[control["request_id"]][1]["result"]["report"]
            self.assertEqual(port.downloads, [
                (control["request_id"], control_file, "1"),
                (proof["request_id"], product["file_id"], "1"),
            ])
            self.assertEqual(product["revision"], 1)
            self.assertNotEqual(observed, sha(raw))

            # Use the observed digest in a distinct, subsequent SDK request.
            # The separate Host contract checks trace where H2 and formal first use consume it.
            scope = {"project_id": port.project, "service": service["id"], "version": service["version"]}
            followup = {**comparison, "expected": {"count": 1, "report": {"$sha256": observed}}}
            with port.connected():
                client = service_trial.ServiceClient(port.admin, port.candidate, scope)
                accepted = client.exercise(port.admin, followup, None)
                self.assertNotEqual(accepted["request_id"], proof["request_id"])
                self.assertEqual(accepted["actual"]["report"]["sha256"], observed)
                self.assertEqual(port.downloads[-1], (accepted["request_id"], product["file_id"], "1"))
                number_format = "0.00"
                self.assertEqual(read_synthetic_cells(output_bytes(panes, number_format), "report.xlsx", panes), 4)
                with self.assertRaisesRegex(Invalid, "report"):
                    client.exercise(port.admin, followup, None)

        changed_first = {**first, "files": [original("calibration-data", b"valve-4,8")]}
        refused, _, error = self.run_trial(service, changed_first, [comparison, selected], handler)
        self.assertIn("重新绑定", error["message"])
        self.assertIn("report", error["location"])
        self.assertEqual(refused.requests, {})

    def test_dynamic_source_rejects_conflicting_or_unrelated_declarations(self):
        service = {"id": "synthetic.stock", "version": 3, "min_files": 2, "max_files": 2,
                   "modes": ["none", "interactive"]}
        files = [original("shelf-map", b"B7,7"), original("stock-ledger", b"B7,1")]
        first = {
            "input": {"bin": "B7"}, "files": files, "expected": {"count": 7},
            "workbook_sources": {"report": {
                "kind": "trial", "case_index": 0, "service": service["id"], "version": service["version"],
            }},
        }
        book = {"$workbook": {"sheets": [
            {"name": "Stock", "columns": ["Count"], "rows": [[7]]},
        ]}}
        positive = {"kind": "positive", "input": first["input"], "files": files,
                    "expected": {"count": 7, "report": book}}
        plan = {"service": service["id"], "version": service["version"],
                "first": first, "cases": [positive]}
        service_trial.validate_workbook_sources(plan, service)

        source = first["workbook_sources"]["report"]
        variants = {
            "missing case position": ({"workbook_sources": {"report": {
                k: v for k, v in source.items() if k != "case_index"
            }}}, {}),
            "wrong case position type": ({"workbook_sources": {"report": {
                **source, "case_index": True,
            }}}, {}),
            "wrong service": ({"workbook_sources": {"report": {**source, "service": "other"}}}, {}),
            "wrong version": ({"workbook_sources": {"report": {**source, "version": 2}}}, {}),
            "missing original": ({"files": [files[0]]}, {}),
            "wrong original order": ({}, {"files": list(reversed(files))}),
            "wrong input": ({}, {"input": {"bin": "B8"}}),
            "wrong workbook field": ({}, {"expected": {"count": 7, "other_report": book}}),
            "wrong interaction mode": ({}, {"interaction_mode": "interactive"}),
            "already signed target field": ({"expected": {
                "count": 7, "report": {"$sha256": sha(b"previous-workbook")},
            }}, {}),
        }
        for reason, (first_change, case_change) in variants.items():
            with self.subTest(reason=reason):
                changed = {**plan, "first": {**first, **first_change},
                           "cases": [{**positive, **case_change}]}
                with self.assertRaises(Invalid) as caught:
                    service_trial.validate_workbook_sources(changed, service)
                self.assertIn("report", caught.exception.details["location"])

    def test_optional_first_with_file_cannot_inherit_a_zero_file_control(self):
        raw = b"device,value\npump-03,7\n"
        attachment = original("pump-inspection-a", raw)
        service = {"id": "synthetic.inspection", "version": 1, "min_files": 0, "max_files": 1}
        inputs = {"device": "pump-03"}
        manual, uploaded = b"synthetic zero-file output", b"synthetic uploaded output"
        first = {"input": inputs, "files": [attachment], "expected": {"report": {"$sha256": sha(uploaded)}}}
        cases = [
            {"kind": "positive", "input": inputs, "expected": {"report": {"$sha256": sha(manual)}}},
            {"kind": "positive", "input": inputs, "files": [attachment], "expected": first["expected"]},
        ]

        def handler(_input, files):
            return {"report-id": uploaded if files else manual}, {"report": {"file_id": "report-id"}}

        port, records, error = self.run_trial(service, first, cases, handler)
        self.assertIsNone(error, "the optional zero-file case must not inherit the attached first order")
        self.assertEqual([row["input_sha256"] for row in records], [[], [sha(raw)]])
        self.assertEqual([row["actual"]["report"]["sha256"] for row in records], [sha(manual), sha(uploaded)])
        self.assertEqual(list(port.uploads.values()), [raw])

    def test_legacy_matching_zero_file_case_still_supplies_download_digest(self):
        service = {"id": "synthetic.unattached", "version": 1, "min_files": 0, "max_files": 0}
        inputs = {"batch": 7}
        data = b"synthetic zero-file output"
        first = {"input": inputs, "expected": {"count": 1}}
        case = {"kind": "positive", "input": inputs, "expected": {"count": 1}}

        def handler(_input, _files):
            return {"report-id": data}, {"report": "report-id", "count": 1}

        port, records, error = self.run_trial(service, first, [case], handler)
        self.assertIsNone(error)
        self.assertEqual(records[0]["first_files"], {"report": sha(data)})
        self.assertEqual(port.downloads, [(records[0]["request_id"], "report-id", "1")])

    def test_changed_business_input_cannot_supply_legacy_first_digest(self):
        service = {"id": "synthetic.inventory", "version": 1, "min_files": 0, "max_files": 0}
        first = {"input": {"store": 2}, "expected": {"count": 2}}
        cases = [
            {"kind": "positive", "input": {"store": number}, "expected": {"count": number}}
            for number in (3, 2)
        ]

        def handler(inputs, _files):
            number = inputs["store"]
            return {"report-id": f"synthetic inventory {number}".encode()}, {
                "report": "report-id", "count": number,
            }

        _, records, error = self.run_trial(service, first, cases, handler)
        self.assertIsNone(error)
        self.assertEqual([row["input"] for row in records], [case["input"] for case in cases])
        self.assertFalse(records[0].get("first_files"))
        self.assertEqual(records[1]["first_files"], {"report": sha(b"synthetic inventory 2")})

    def test_required_original_and_cells_keep_separate_output_digest(self):
        cases = [
            ("synthetic.inspection", "pump-03", b"device,value\npump-03,7\n"),
            ("synthetic.inventory", "store-02", b"bin,total\nstore-02,7\n"),
        ]
        for service_name, item, raw in cases:
            with self.subTest(service=service_name):
                service = {"id": service_name, "version": 1, "min_files": 1, "max_files": 1}
                workbook = {"sheets": [{"name": "Entries", "columns": ["Item", "Value"], "rows": [[item, 7]]}]}
                attachment = original(f"{item}-material", raw)
                first = {"input": {"item": item}, "files": [attachment], "expected": {
                    "report": {"$sha256": sha(output_bytes(workbook, "0.0"))},
                }}
                case = {"kind": "positive", "input": first["input"], "files": [attachment],
                        "expected": {"report": {"$workbook": workbook}}}

                def handler(inputs, uploads):
                    self.assertEqual(uploads, [raw])
                    produced = {"sheets": [{"name": "Entries", "columns": ["Item", "Value"],
                                            "rows": [[inputs["item"], 7]]}]}
                    data = output_bytes(produced, "0.0")
                    return {"report-id": data}, {"report": {"file_id": "report-id"}}

                port, records, error = self.run_trial(service, first, [case], handler)
                self.assertIsNone(error)
                row = records[0]
                self.assertEqual(row["input_sha256"], [sha(raw)])
                self.assertEqual(row["actual"]["report"], case["expected"]["report"])
                wanted = first["expected"]["report"]["$sha256"]
                self.assertTrue(any(w.get("field") == "report" and w.get("sha256") == wanted
                                    and w.get("verified_cells") == 4 for w in row["workbooks"]))
                self.assertEqual(port.downloads, [(row["request_id"], "report-id", "1")])
                self.assertNotEqual(wanted, sha(raw))

    def test_format_only_change_cannot_satisfy_signed_first_output_sha(self):
        service = {"id": "synthetic.inventory", "version": 1, "min_files": 1, "max_files": 1}
        attachment = original("bins-original", b"store-02,7")
        workbook = {"sheets": [{"name": "Stock", "columns": ["Count"], "rows": [[7]]}]}
        intended = sha(output_bytes(workbook, "0.0"))
        first = {"input": {"store": 2}, "files": [attachment], "expected": {
            "report": {"$sha256": intended},
        }}
        cells_case = {"kind": "positive", "input": first["input"], "files": [attachment],
                      "expected": {"report": {"$workbook": workbook}}}
        digest_case = {"kind": "positive", **first}

        for number_format in ("0.0", "0.00"):
            with self.subTest(number_format=number_format):
                def handler(_inputs, _files):
                    produced = {"sheets": [{"name": "Stock", "columns": ["Count"], "rows": [[7]]}]}
                    return {"stock-file": output_bytes(produced, number_format)}, {"report": "stock-file"}

                _, cell_records, cell_error = self.run_trial(service, None, [cells_case], handler)
                self.assertIsNone(cell_error, "the codec's format is outside the signed cell values")
                self.assertEqual(cell_records[0]["actual"]["report"], cells_case["expected"]["report"])
                obtained = sha(output_bytes(workbook, number_format))
                self.assertIn(obtained, [w["sha256"] for w in cell_records[0]["workbooks"]])

                _, digest_records, digest_error = self.run_trial(service, first, [digest_case], handler)
                if number_format == "0.0":
                    self.assertIsNone(digest_error)
                    self.assertEqual(digest_records[0]["actual"]["report"]["sha256"], intended)
                else:
                    self.assertNotEqual(obtained, intended)
                    self.assertIsNotNone(digest_error)
                    self.assertEqual(digest_error["location"], "report")
                    self.assertRegex(digest_error["message"], "摘要|文件")

    def test_same_name_changed_bytes_do_not_pass_as_sealed_input(self):
        for content, changed in [(b"pump-03,7", b"pump-03,8"), (b"store-02,7", b"store-02,8")]:
            with self.subTest(content=content):
                original_file = original("expected-material", content)
                changed_file = {**original_file, "content_base64": base64.b64encode(changed).decode()}
                service = {"id": "synthetic.required", "version": 1, "min_files": 1, "max_files": 1}
                first = {"input": {}, "files": [original_file], "expected": {"count": 1}}
                case = {"kind": "positive", "input": {}, "files": [changed_file], "expected": {"count": 1}}
                port, _, error = self.run_trial(service, first, [case], unavailable)
                self.assertIsNotNone(error)
                self.assertEqual(error["code"], "digest_mismatch")
                self.assertEqual(error["location"], original_file["name"])
                self.assertEqual(port.uploads, {})
                self.assertEqual(port.downloads, [])

    def test_other_workbook_field_cannot_satisfy_signed_digest(self):
        service = {"id": "synthetic.inventory", "version": 1, "min_files": 1, "max_files": 1}
        original_file = original("bins-original", b"store-02,7")
        expected_bytes = b"synthetic inventory report"
        first = {"input": {"store": 2}, "files": [original_file],
                 "expected": {"report": {"$sha256": sha(expected_bytes)}}}
        case = {"kind": "positive", **first}

        def handler(_input, _files):
            return {"correct-file": expected_bytes, "wrong-file": b"other report"}, {"report": "wrong-file"}

        _, _, error = self.run_trial(service, first, [case], handler)
        self.assertIsNotNone(error)
        self.assertEqual(error["location"], "report")
        self.assertRegex(error["message"], "文件|摘要")
