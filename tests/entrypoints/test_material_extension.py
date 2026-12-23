"""The packed document extension reports a failed runner the way the Host's own SDK path does."""

import importlib.util
import json
import unittest
from pathlib import Path
from subprocess import CompletedProcess
from unittest import mock

ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location(
    "material_document", ROOT / "extensions/material-document/extension/main.py"
)
adapter = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(adapter)


def refusal(error):
    """The failure the adapter raises when the runner answers with `error`."""
    reply = json.dumps({"ok": False, "error": error}).encode()
    with (
        mock.patch.object(adapter, "runner_env", dict),
        mock.patch.object(adapter.subprocess, "run", return_value=CompletedProcess([], 1, reply)),
    ):
        try:
            adapter.run_runner({"operation": "pdf_read"})
        except adapter.Failure as failure:
            return failure.code, str(failure)
    raise AssertionError("the refusal was accepted")


class RunnerFailures(unittest.TestCase):
    def test_a_missing_or_silent_tool_is_an_unavailable_dependency(self):
        for code in ("missing_dependency", "dependency_unavailable"):
            with self.subTest(code):
                self.assertEqual(
                    refusal({"code": code, "message": "缺少本机解析器 pdftotext"}),
                    ("dependency_unavailable", "缺少本机解析器 pdftotext"),
                )

    def test_any_other_refusal_is_about_the_request(self):
        for error in ({"code": "unreadable", "message": "文件已损坏"}, {}, None):
            with self.subTest(error):
                self.assertEqual(refusal(error)[0], "invalid_params")


if __name__ == "__main__":
    unittest.main()
