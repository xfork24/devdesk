"""Focused, offline file and calculation contracts. No live credentials."""

import base64
import io
import json
import subprocess
import sys
import unittest
import xml.etree.ElementTree as ET
import zipfile
from pathlib import Path
from unittest.mock import patch

from openpyxl import Workbook, load_workbook
from PIL import Image

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "sdk/domain/lib/materials"))
from inputs import Invalid, digest
from ocr_engines import candidate
from run import process


def material(name, data):
    return {
        "name": name,
        "sha256": digest(data),
        "content_base64": base64.b64encode(data).decode(),
    }


def excel(title, rows, hide=False):
    wb = Workbook()
    ws = wb.active
    ws.title = title
    for row in rows:
        ws.append(row)
    if hide:
        ws.row_dimensions[2].hidden = True
    output = io.BytesIO()
    wb.save(output)
    return material(title + ".xlsx", output.getvalue())


class OfficeMaterials(unittest.TestCase):
    def test_ocr_scores_require_complete_evidence_and_preserve_provenance(self):
        for kind, source in (
            ("apple_vision", "engine"),
            ("vision_llm", "model_estimate"),
        ):
            row = candidate({"text": "A", "confidence": 0}, kind)
            self.assertEqual((row["confidence"], row["confidence_source"]), (0, source))
        for bad in (True, -0.1, 1.1, float("nan"), "0.9"):
            with self.assertRaises(Invalid):
                candidate({"text": "A", "confidence": bad}, "ocr_model")
        for unit in ("words", "lines", "cells"):
            parts = [
                {"text": "A", "confidence": 0.94},
                {"text": "B", "confidence": 0.81},
            ]
            row = candidate({"text": "A B", unit: parts}, "ocr_model")
            self.assertEqual(
                (row["confidence"], row["confidence_source"]), (0.81, "min_" + unit)
            )
            for incomplete in (parts[:1], [parts[0], {"text": "B"}], parts[::-1]):
                row = candidate({"text": "A B", unit: incomplete}, "ocr_model")
                self.assertIsNone(row["confidence"])
                self.assertEqual(row["confidence_source"], "unavailable")

    def test_local_ocr_model_scores_by_its_least_certain_token(self):
        import ocr_engines

        engine = {
            "kind": "local_model",
            "model": "glm-ocr:latest",
            "endpoint": "http://127.0.0.1:11434/api/chat",
            "prompt": "Text Recognition:",
        }

        def reply(body):
            class Response(io.BytesIO):
                status = 200

                def __enter__(self):
                    return self

                def __exit__(self, *_):
                    return False

            return lambda *_args, **_kw: Response(json.dumps(body).encode())

        cases = (
            (
                {"message": {"content": "SB 07-19"}, "logprobs": [
                    {"token": "SB", "logprob": -0.01},
                    {"token": " ", "logprob": -5.0},
                    {"token": "07", "logprob": -0.4},
                ]},
                ("SB 07-19", round(__import__("math").exp(-0.4), 4)),
            ),
            ({"message": {"content": "```markdown\n\n```"}, "logprobs": [
                {"token": "```", "logprob": -1.2}]}, ("", None)),
        )
        for body, expected in cases:
            body = {"model": "glm-ocr:latest", "done": True, "done_reason": "stop", **body}
            with patch("urllib.request.OpenerDirector.open", reply(body)):
                row, _ = ocr_engines.post_local_model(engine, "AA==", 5)
            self.assertEqual((row["text"], row["confidence"]), expected)
            self.assertEqual(
                candidate(row, "local_model")["confidence_source"],
                "token_min" if expected[1] is not None else "unavailable",
            )
        wrong = {"model": "other", "done": True, "message": {"content": "x"}}
        with patch("urllib.request.OpenerDirector.open", reply(wrong)):
            with self.assertRaises(Invalid):
                ocr_engines.post_local_model(engine, "AA==", 5)

    def test_lighton_reads_without_thinking_and_its_latex_becomes_page_text(self):
        import ocr_engines

        engine = {
            "kind": "local_model",
            "model": "maternion/LightOnOCR-3:4b",
            "endpoint": "http://127.0.0.1:11434/api/chat",
            "prompt": "Transcribe the text in this image.",
            "think": False,
        }
        sent = []

        def reply(content):
            class Response(io.BytesIO):
                status = 200

                def __enter__(self):
                    return self

                def __exit__(self, *_):
                    return False

            def open_(_self, request, *_args, **_kw):
                sent.append(json.loads(request.data))
                body = {"model": engine["model"], "done": True, "done_reason": "stop",
                        "message": {"content": content},
                        "logprobs": [{"token": "3", "logprob": -0.2}]}
                return Response(json.dumps(body).encode())

            return open_

        cases = (
            ("```latex\n300 \\times 300\n```", "300×300"),
            ("```latex\n\\mathrm{TT} \\mathrm{F} 3-21940(\\mathrm{KL})\n```", "TTF3-21940(KL)"),
            ("$$\n\\frac { 3 0 0 \\times 3 0 0 } { }\n$$", "300×300"),
            ("\\( 33.5 \\mathrm{~m} \\)", "33.5 m"),
            ("$\\phi 20$", "φ20"),
            ("<figure>\n### Figure\nThe text reads \"2300 KN\".\n</figure>", ""),
            ("<table>\n  <tr>\n    <td>120</td>\n  </tr>\n</table>", "120"),
            ("<table><tr><td>A &amp; B</td><td>7</td></tr><tr><td>x</td></tr></table>",
             "A & B 7\nx"),
            ("$$\\overline{\\mathrm{TTF3-23316(CL)}_{n}}$$", "TTF3-23316(CL)n"),
            (
                "$$\n\\overline { { \\mathrm { T T F 3 - 2 3 3 1 6 ( c l ) } } }"
                " _ { \\mathrm { n } }\n$$",
                "TTF3-23316(cl)n",
            ),
            ("$\\frac { 1 } { 2 } \\mathrm { ~ k N }$", "1/2 kN"),
            ("$12 m^{2}$", "12m²"),
            ("SB 07 - 19", "SB 07 - 19"),
            ("C:\\path", "C:\\path"),
        )
        for content, expected in cases:
            with patch("urllib.request.OpenerDirector.open", reply(content)):
                row, _ = ocr_engines.post_local_model(engine, "AA==", 5)
            self.assertEqual(row["text"], expected, content)
            self.assertEqual(row["confidence"] is None, not expected)
        self.assertIs(sent[0]["think"], False)
        self.assertEqual(sent[0]["messages"][0]["content"], engine["prompt"])
        glm = {**engine, "model": "glm-ocr:latest"}
        glm.pop("think")
        # The reply names the other model, so it is refused.
        with (
            patch("urllib.request.OpenerDirector.open", reply("x")),
            self.assertRaises(Invalid),
        ):
            ocr_engines.post_local_model(glm, "AA==", 5)
        self.assertNotIn("think", sent[-1])

    def test_each_local_model_extension_offers_its_own_profile(self):
        import ocr_engines

        rows = [
            {"model": "glm-ocr:latest", "profile": "ocr.local"},
            {"model": "maternion/LightOnOCR-3:4b", "profile": "ocr.lighton", "think": False},
            {"model": "duplicate", "profile": "ocr.lighton"},
        ]
        models = ocr_engines.offered_models(rows)
        self.assertEqual(list(models), ["ocr.local", "ocr.lighton"])
        self.assertEqual(models["ocr.lighton"]["model"], "maternion/LightOnOCR-3:4b")
        # A Host from before per-extension profiles sent one model, no profile id.
        self.assertEqual(list(ocr_engines.offered_models([{"model": "m"}])), ["ocr.local"])
        with patch.object(ocr_engines, "_MODELS", models):
            listed = {p["id"]: p["engines"] for p in ocr_engines.profiles()}
        self.assertEqual(
            [ocr_engines.engine_key(e) for e in listed["local"]],
            ["ocr.local", "ocr.lighton", "apple_vision", "tesseract"],
        )
        self.assertEqual(
            [ocr_engines.engine_key(e) for e in listed["ocr.lighton"]], ["ocr.lighton"]
        )

    def test_a_local_model_that_cannot_load_in_time_is_skipped(self):
        import time as clock

        import ocr_engines

        engine = {"model": "m", "endpoint": "http://127.0.0.1:9/api/chat", "available": True}

        def refuse(*_args, **_kw):
            raise OSError("connection refused")

        with patch("urllib.request.OpenerDirector.open", refuse):
            loaded = ocr_engines.load_local_model(engine, clock.monotonic() + 60)
        self.assertFalse(loaded["available"])
        # No time left for loading and the fallbacks: no request is sent.
        with patch("urllib.request.OpenerDirector.open", side_effect=AssertionError):
            late = ocr_engines.load_local_model(engine, clock.monotonic() + 5)
        self.assertFalse(late["available"])
        self.assertTrue(engine["available"])

    def test_workbook_creation_and_range_read_use_typed_cells(self):
        request = {
            "operation": "workbook",
            "materials": [],
            "workbook": {
                "sheets": [
                    {
                        "name": "Inventory",
                        "columns": ["Item", "Stock", "Released"],
                        "number_formats": [None, '0.00 "units"', None],
                        "rows": [
                            ["=A1", 0, True],
                            [None, "", False],
                            [None, None, None],
                        ],
                    },
                    {"name": "Notes", "columns": ["Note"], "rows": []},
                ]
            },
        }
        produced = process(request)
        self.assertTrue(produced["verified"])
        self.assertEqual(produced, process(request))
        source = material("Inventory.xlsx", base64.b64decode(produced["output_base64"]))
        wb = load_workbook(io.BytesIO(base64.b64decode(produced["output_base64"])))
        self.assertEqual(wb["Inventory"]["B2"].number_format, '0.00 "units"')
        read = process(
            {
                "operation": "workbook_read",
                "materials": [source],
                "range": {
                    "sheet": "Inventory",
                    "first_row": 2,
                    "rows": 3,
                    "columns": 3,
                },
            }
        )
        self.assertEqual(read["sheets"], ["Inventory", "Notes"])
        self.assertEqual(
            read["rows"],
            [
                [
                    {"type": "s", "value": "=A1"},
                    {"type": "n", "value": 0},
                    {"type": "b", "value": True},
                ],
                [None, None, {"type": "b", "value": False}],
                [None, None, None],
            ],
        )

    def test_ocr_rejects_regions_outside_the_normalized_image(self):
        with self.assertRaisesRegex(Invalid, "图片范围"):
            process(
                {
                    "operation": "recognize",
                    "materials": [material("sample.png", b"opaque")],
                    "regions": [{"key": "label", "rect": [0.75, 0, 0.5, 1]}],
                }
            )

    def test_ocr_keeps_region_labels_with_slashes_and_unicode(self):
        image = io.BytesIO()
        Image.new("RGB", (16, 16), "white").save(image, format="PNG")
        request = {
            "operation": "recognize",
            "materials": [material("inventory.png", image.getvalue())],
            "regions": [
                {"key": "Rack/A", "rect": [0, 0, 0.5, 1]},
                {"key": "库存/余量", "rect": [0.5, 0, 0.5, 1]},
            ],
        }
        with (
            patch(
                "ocr_engines.local_engine",
                side_effect=lambda k: {"available": k == "tesseract"},
            ),
            patch(
                "ocr_engines.ocr",
                return_value={"words": [{"text": "10", "confidence": 90}]},
            ),
        ):
            result = process(request)
        self.assertEqual(
            [region["key"] for region in result["materials"][0]["regions"]],
            ["Rack/A", "库存/余量"],
        )
        self.assertEqual(
            [r["text"] for r in result["materials"][0]["regions"]], ["10", "10"]
        )
        for region in result["materials"][0]["regions"]:
            self.assertEqual(region["confidence"], 0.9)
            self.assertEqual(region["confidence_source"], "min_words")
        for invalid in ("Rack/A", " ", "Rack\nB", "A" * 49):
            with self.subTest(key=invalid), self.assertRaisesRegex(Invalid, "标识"):
                request["regions"][1]["key"] = invalid
                process(request)


class Reports(unittest.TestCase):
    def setUp(self):
        self.plan = json.loads(
            (ROOT / "tests/fixtures/domain-models/report-plan.json").read_text()
        )
        self.day = "2026-12-14"
        self.rows = [
            ["项目", "工区", "工程量", "日期", "单位"],
            ["一", "A", 12, self.day, "m3"],
            ["一", "A", 18, self.day, "m3"],
            ["一", "小计", 30, self.day, "m3"],
        ]
        self.hours = [
            ["项目", "工区", "工时", "日期"],
            ["一", "A", 3, self.day],
            ["一", "A", 9, self.day],
        ]
        self.request = {
            "day": self.day,
            "plan": self.plan,
            "operation": "preview",
            "materials": [excel("工程量", self.rows), excel("人工", self.hours)],
        }

    def test_separate_aggregation_then_read_back(self):
        result = process(self.request)
        self.assertEqual(
            result["samples"][0]["values"], ["一", "A", "30", "12", "2.50"]
        )
        self.assertEqual(result["samples"][0]["cells"], [["C2", "C3"], ["C2", "C3"]])
        self.assertEqual(result["sources"][0]["excluded"], 1)
        self.request["operation"] = "render"
        built = process(self.request)
        self.assertEqual(built["plan_digest"], result["plan_digest"])
        self.assertEqual(built["sha256"], process(self.request)["sha256"])
        self.assertEqual(result["samples"], built["samples"])
        ws = load_workbook(io.BytesIO(base64.b64decode(built["output_base64"])))["日报"]
        self.assertEqual(ws["A1"].value, self.day)
        self.assertEqual([c.value for c in ws[3]], ["一", "A", 30, 12, 2.5])

    def test_subtotal_column_does_not_drop_other_keys_with_same_text(self):
        from verify import groups

        source = self.plan["sources"][0]
        source["subtotal_key"] = "工区"
        self.rows += [
            ["总计", "B", 9, self.day, "m3"],
            ["总计", "小计", 99, self.day, "m3"],
        ]
        self.hours.append(["总计", "B", 4, self.day])
        quantity = excel("工程量", self.rows)
        self.request["materials"] = [quantity, excel("人工", self.hours)]
        actual = process(self.request)
        self.assertEqual(
            actual["samples"][1]["values"], ["总计", "B", "9", "4", "2.25"]
        )
        self.assertEqual(actual["sources"][0]["excluded"], 2)
        self.assertEqual(
            groups(quantity, source, self.day), ({("一", "A"): 30, ("总计", "B"): 9}, 3)
        )
        del source["subtotal_key"]
        self.assertEqual(groups(quantity, source, self.day), ({("一", "A"): 30}, 2))
        with self.assertRaises(Invalid):
            process(self.request)
        source["subtotal_key"] = "日期"
        with self.assertRaises(Invalid):
            process({"operation": "compile", "plan": self.plan})
        source["subtotal_key"] = "工区"
        del source["subtotal_labels"]
        with self.assertRaises(Invalid):
            process({"operation": "compile", "plan": self.plan})

    def test_reject_wrong_date_hidden_untrusted_formula_units_and_key(self):
        for index, item in enumerate(["另一项目", "B", "=1+1", "2026-12-13", "cm3"]):
            rows = [row[:] for row in self.rows]
            rows[1][index] = item
            self.request["materials"][0] = excel("工程量", rows)
            with self.subTest(index=index), self.assertRaises(Invalid) as raised:
                process(self.request)
            if index >= 2:
                location = raised.exception.details["location"]
                self.assertEqual(
                    location, "工程量.xlsx / 工程量!" + "ABCDE"[index] + "2"
                )
        self.request["materials"][0] = excel("工程量", self.rows, True)
        with self.assertRaisesRegex(Invalid, "隐藏"):
            process(self.request)

    def test_zero_no_unit_mix_and_declared_operations_only(self):
        self.request["materials"][1] = excel(
            "人工", [self.hours[0], ["一", "A", 0, self.day]]
        )
        for operation in ["divide", "add", "subtract", "eval"]:
            self.plan["compute"]["op"] = operation
            with self.subTest(operation=operation), self.assertRaises(Invalid):
                process(self.request)

    def test_hidden_field_ranges_and_headers_are_blocked_in_both_paths(self):
        from verify import groups

        # Put non-business columns before the actual source so a hidden range
        # can start outside the contract and end on a required field.
        wb = Workbook()
        ws = wb.active
        ws.title = "工程量"
        ws.append(["说明"])
        for row in self.rows:
            ws.append(["备注", "来源", *row])
        source = self.plan["sources"][0]
        source.update(header=2)
        for start, end, expected in [
            ("A", "C", "C2"),
            ("E", "E", "E2"),
            ("G", "K", "G2"),
            ("A", "B", None),
            ("H", "M", None),
            (None, None, "A2"),
        ]:
            ws.column_dimensions.clear()
            ws.row_dimensions[2].hidden = not start
            if start:
                ws.column_dimensions.group(start, end, hidden=True)
            raw = io.BytesIO()
            wb.save(raw)
            self.request["materials"][0] = doc = material("工程量.xlsx", raw.getvalue())
            with self.subTest(start=start, end=end):
                if not expected:
                    self.assertEqual(process(self.request)["row_count"], 1)
                    self.assertEqual(groups(doc, source, self.day)[1], 2)
                    continue
                with self.assertRaisesRegex(Invalid, "隐藏") as produced:
                    process(self.request)
                with self.assertRaisesRegex(Invalid, "隐藏") as audited:
                    groups(doc, source, self.day)
                for result in (produced, audited):
                    self.assertTrue(
                        result.exception.details["location"].endswith("!" + expected)
                    )
        wb.close()

    def test_reject_hidden_report_header_date_and_rows(self):
        from verify import verify

        self.request.update(operation="render")
        baseline = base64.b64decode(process(self.request)["output_base64"])
        for index in [1, 2, 3, "B", "default"]:
            with self.subTest(index=index):
                wb = load_workbook(io.BytesIO(baseline))
                ws = wb["日报"]
                if index == "B":
                    ws.column_dimensions.group("B", "D", hidden=True)
                elif index == "default":
                    ws.sheet_format.zeroHeight = True
                else:
                    ws.row_dimensions[index].hidden = True
                raw = io.BytesIO()
                wb.save(raw)
                wb.close()
                doc = material("report.xlsx", raw.getvalue())
                with self.assertRaisesRegex(Invalid, "隐藏"):
                    verify({**self.request, "output": doc})
                plan = json.loads(json.dumps(self.plan))
                plan["output"].update(template_sha256=doc["sha256"], capacity=1)
                with self.assertRaisesRegex(Invalid, "隐藏"):
                    process(
                        dict(
                            self.request,
                            plan=plan,
                            materials=[*self.request["materials"], doc],
                        )
                    )

    def test_compile_requires_closed_sources_operations_and_output(self):
        def compile_report(plan):
            return process({"operation": "compile", "plan": plan})["plan_digest"]

        self.assertEqual(
            compile_report(self.plan), compile_report(dict(reversed(self.plan.items())))
        )
        for location, adjust in (
            ("sources/0", lambda p: p["sources"][0].update(value="项目")),
            ("sources", lambda p: p["sources"][1].update(keys=["项目"])),
            ("compute/op", lambda p: p["compute"].update(op="subtract")),
            ("compute/op", lambda p: p["compute"].update(op="经项目负责人决定")),
            ("compute", lambda p: p["compute"].update(unresolved="班次待定")),
            ("output/date_cell", lambda p: p["output"].update(date_cell="A2")),
            ("output/columns", lambda p: p["output"]["columns"].pop()),
            ("output", lambda p: p["output"].update(formula="=C3/D3")),
        ):
            plan = json.loads(json.dumps(self.plan))
            adjust(plan)
            with (
                self.subTest(location=location),
                self.assertRaises(Invalid) as rejected,
            ):
                compile_report(plan)
            self.assertEqual(rejected.exception.details["code"], "invalid_plan")
            self.assertEqual(rejected.exception.details["location"], location)

    def test_template_and_integrity(self):
        template = excel("日报", [[self.day], self.plan["output"]["columns"]])
        self.plan["output"].update(template_sha256=template["sha256"], capacity=1)
        self.request.update(operation="render")
        with self.assertRaises(Invalid):
            process(self.request)
        self.request["materials"].append(template)
        self.assertTrue(process(self.request)["verified"])
        template["sha256"] = "0" * 64
        with self.assertRaisesRegex(Invalid, "封存"):
            process(self.request)

    def test_settlement_is_grouped_requires_worker_and_is_independently_audited(self):
        from verify import verify

        self.rows[1][2], self.rows[2][2] = 12.5, 18.45
        self.hours[1][2], self.hours[2][2] = 3.2, 7.9
        self.request["materials"] = [
            excel("工程量", self.rows),
            excel("人工", self.hours),
        ]
        self.plan["compute"]["settlement"] = {
            "left": {"mode": "floor", "increment": "1"},
            "right": {"mode": "ceil", "increment": "0.5"},
        }
        preview = process(self.request)
        self.assertEqual(
            preview["samples"][0]["values"], ["一", "A", "30", "11.5", "2.61"]
        )
        raw = process(dict(self.request, plan={"spec": self.plan, "raw": True}))
        self.assertEqual(
            raw["raw_groups"], [{"key": ["一", "A"], "left": "30.95", "right": "11.1"}]
        )
        render = dict(self.request, operation="render")
        with self.assertRaisesRegex(Invalid, "领域包"):
            process(render)
        accepted = {"key": ["一", "A"], "left": "30", "right": "11.5"}
        for bad in (
            [],
            [accepted] * 2,
            raw["raw_groups"],
            [dict(accepted, left="31")],
            [dict(accepted, right="11.0")],
            [dict(accepted, key=["一", "B"])],
            [dict(accepted, right="12")],
            [dict(accepted, left="NaN")],
        ):
            with self.subTest(result=bad), self.assertRaises(Invalid):
                process(dict(render, plan={"spec": self.plan, "settled": bad}))
        result = process(dict(render, plan={"spec": self.plan, "settled": [accepted]}))
        self.assertEqual(preview["plan_digest"], result["plan_digest"])
        output = material("日报.xlsx", base64.b64decode(result["output_base64"]))
        self.assertTrue(verify(dict(self.request, output=output))["verified"])
        self.plan["compute"]["settlement"]["right"]["increment"] = "1"
        with self.assertRaisesRegex(Invalid, "独立复算"):
            verify(dict(self.request, output=output))

    def test_settlement_uses_complete_groups_or_rejects_over_budget(self):
        self.plan["compute"]["settlement"] = {
            "left": {"mode": "floor", "increment": "1"},
            "right": {"mode": "ceil", "increment": "0.5"},
        }

        def groups(count):
            points = [[str(i), "A", i + 1, self.day] for i in range(count)]
            return process(
                {
                    **self.request,
                    "plan": {"spec": self.plan, "raw": True},
                    "materials": [
                        excel("工程量", [self.rows[0], *[[*p, "m3"] for p in points]]),
                        excel("人工", [self.hours[0], *points]),
                    ],
                }
            )

        self.assertEqual(37, len(groups(37)["raw_groups"]))
        with self.assertRaisesRegex(Invalid, "16 KiB"):
            groups(512)

    def test_ocr_requires_structured_output_without_external_config(self):
        from PIL import Image

        picture = io.BytesIO()
        Image.new("RGB", (40, 40), "white").save(picture, format="PNG")
        request = {
            "operation": "inspect",
            "materials": [material("note.png", picture.getvalue())],
        }
        with patch("inputs.external", side_effect=[b"eng", b"plain text"]) as run:
            with self.assertRaisesRegex(Invalid, "Tesseract"):
                process(request)
            self.assertEqual(
                run.call_args.args[0][-2:], ["-c", "tessedit_create_tsv=1"]
            )

    def test_inspect_unrecognized_materials(self):
        docs = process(
            {
                "operation": "inspect",
                "materials": [
                    material("现场.dwg", bytes([255, 0, 4, 2])),
                    material("日志", "施工记录".encode()),
                    material("record.data", ("桩" * 3000).encode()),
                ],
            }
        )["materials"]
        self.assertTrue(docs[0]["unsupported"] and docs[0]["partial"])
        self.assertNotIn("text", docs[0])
        self.assertEqual(docs[1]["text"], "施工记录")
        self.assertTrue(docs[2]["partial"])
        self.assertNotIn("�", docs[2]["text"])

    def test_preview_boundaries(self):
        payload = io.BytesIO()
        with zipfile.ZipFile(payload, "w") as archive:
            archive.writestr(
                "word/document.xml",
                '<w:body xmlns:w="urn:word"><w:p><w:t>hello</w:t></w:p></w:body>',
            )
        items = process(
            {
                "operation": "inspect",
                "materials": [
                    self.request["materials"][0],
                    material("notes.md", b"A" * 9000),
                    material("notes.csv", b"x,y\n1,2\n"),
                    material("note.docx", payload.getvalue()),
                    material("evidence.json", b'{"stage":"proposal"}'),
                ],
            }
        )["materials"]
        amount = items[0]["sheets"][0]["rows"][1][2]
        self.assertEqual(amount["cell"], "C2")
        self.assertEqual(amount["data_type"], "n")
        self.assertEqual(amount["number_format"], "General")
        self.assertTrue(items[1]["partial"])
        self.assertEqual(items[2]["rows"][1]["values"], ["1", "2"])
        self.assertEqual(items[3]["paragraphs"][0]["text"], "hello")
        self.assertEqual(items[4]["text"], '{"stage":"proposal"}')

    def test_formula_cache_is_evidence_only_and_hidden_rows_are_located(self):
        rows = [row[:] for row in self.rows]
        rows[1][2] = "=6+6"
        source = base64.b64decode(excel("工程量", rows, True)["content_base64"])
        payload = io.BytesIO()
        with (
            zipfile.ZipFile(io.BytesIO(source)) as src,
            zipfile.ZipFile(payload, "w") as dst,
        ):
            for key in src.namelist():
                data = src.read(key)
                if key == "xl/worksheets/sheet1.xml":
                    sheet = ET.fromstring(data)
                    cache = sheet.find(".//{*}c[@r='C2']/{*}v")
                    cache.text = "12"
                    data = ET.tostring(sheet)
                dst.writestr(key, data)
        book = material("工程量.xlsx", payload.getvalue())
        [item] = process({"operation": "inspect", "materials": [book]})["materials"]
        sheet = item["sheets"][0]
        self.assertEqual(sheet["hidden_rows"], [2])
        formula = sheet["rows"][1][2]
        self.assertEqual(
            (formula["cell"], formula["value"], formula["cached"]), ("C2", "=6+6", "12")
        )
        self.assertTrue(formula["requires_recalculation"])
        self.request["plan"]["sources"][0]["hidden"] = "include"
        self.request["materials"][0] = book
        with self.assertRaises(Invalid) as rejected:
            process(self.request)
        self.assertIn("C2", rejected.exception.details["location"])

    def test_truncated_inputs_are_explicit_and_same_names_keep_distinct_bytes(self):
        items = process(
            {
                "operation": "inspect",
                "materials": [
                    material("说明.txt", b"Approved scope"),
                    material("说明.txt", b"Revised scope"),
                    material("rows.csv", b"id,val\n" + b"A,12\n" * 25),
                ],
            }
        )["materials"]
        self.assertNotEqual(items[0]["sha256"], items[1]["sha256"])
        self.assertEqual(items[1]["text"], "Revised scope")
        self.assertTrue(items[2]["partial"])
        self.assertEqual((items[2]["row_count"], items[2]["rows"][-1]["row"]), (26, 20))
        with self.assertRaisesRegex(Invalid, "CSV 超出范围"):
            process(
                {
                    "operation": "inspect",
                    "materials": [material("wide.csv", b"1," * 256 + b"1")],
                }
            )

    def test_damaged_materials_fail_without_a_partial_success_or_echo(self):
        for name in ("book.xlsx", "scan.pdf", "screenshot.png", "draft.docx"):
            with self.subTest(name=name):
                body = {
                    "operation": "inspect",
                    "materials": [
                        material("notes.txt", b"valid"),
                        material(name, b"private-sample-invalid"),
                    ],
                }
                data = subprocess.check_output(
                    [sys.executable, "-B", ROOT / "sdk/domain/lib/materials/run.py"],
                    input=json.dumps(body).encode(),
                )
                self.assertNotIn(b"private-sample-invalid", data)
                result = json.loads(data)
                self.assertFalse(result["ok"])
                self.assertEqual(result["error"]["code"], "invalid_material")
                self.assertNotIn("result", result)

    def test_no_paths_in_managed_mode(self):
        with self.assertRaisesRegex(Invalid, "仅接受封存"):
            process(
                {
                    "operation": "inspect",
                    "materials": [{"path": "nope", "name": "a.txt"}],
                }
            )


if __name__ == "__main__":
    unittest.main()
