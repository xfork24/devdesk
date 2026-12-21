"""File proof unit tests. No running Host, credentials, or production packages."""

import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(
    0, str(Path(__file__).resolve().parents[2] / "sdk/domain/lib/materials")
)
from inputs import Invalid, digest
from service_trial import ServiceClient, page_cell_problems


class TrialFiles(unittest.TestCase):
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



class PageCells(unittest.TestCase):
    """The platform page draws cell boxes on images[file]: file is 0-based."""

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
