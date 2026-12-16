"""File proof unit tests. No running Host, credentials, or production packages."""

import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(
    0, str(Path(__file__).resolve().parents[2] / "sdk/domain/lib/materials")
)
from inputs import Invalid, digest
from service_trial import ServiceClient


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


if __name__ == "__main__":
    unittest.main()
