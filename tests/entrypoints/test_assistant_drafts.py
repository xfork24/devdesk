"""Feature draft enrollment through the formal software project authority."""

import sys
import tempfile
import time
import unittest
from pathlib import Path
from unittest.mock import Mock

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts/release"))
import assistant_delivery as ops


class DraftAuthority(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        self.path = self.root / "queue/authority.json"
        self.spec = dict(
            project="p",
            operator="alice",
            digest="sha",
            expires=time.time_ns() // 1_000_000 + 60_000,
        )
        self.domain = dict(
            domain="software-development",
            package={"digest": "sha"},
            projects=[dict(project_id="p", current=True)],
        )
        self.api = Mock()
        self.api.rpc.side_effect = lambda method: {
            "query.domain.active": {
                "domains": [{"active": {"digest": "sha"}, "epoch": 7}]
            },
            "query.domain.services": {"domains": [self.domain]},
        }[method]

    def enroll(self):
        return ops.enroll_drafts(self.root, self.spec, self.api)

    def test_same_binding_as_delivery_without_publisher_or_workflow(self):
        result = self.enroll()
        g = ops.read(self.path)
        self.assertEqual(result, dict(project="p", authority=ops.fingerprint(g)))
        self.assertEqual(g, {**ops.grant(self.api, self.spec), "drafts_only": True})
        self.assertEqual(g["epoch"], 7)
        self.assertEqual(g["drafts"]["type_ref"], "software-development.feature:1")
        self.assertTrue(
            {"target", "destination", "workflow", "configuration"}.isdisjoint(g)
        )
        self.assertFalse((self.root / "recipe.json").exists())
        self.assertFalse(self.path.parent.stat().st_mode & 0o077)

    def test_no_overwrite_or_conversion_of_existing_station(self):
        self.enroll()
        original = self.path.read_bytes()
        self.spec["operator"] = "bob"
        with self.assertRaises(FileExistsError):
            self.enroll()
        self.assertEqual(original, self.path.read_bytes())
        self.path.unlink()
        (self.root / "recipe.json").touch()
        with self.assertRaises(ValueError):
            self.enroll()
        self.assertFalse(self.path.exists())

    def test_no_grant_for_invalid_subject_expiry_package_or_entity(self):
        for key, value in [
            ("operator", " "),
            ("expires", 1),
            ("digest", "old"),
            ("type_ref", "other"),
            ("project", "q"),
        ]:
            with self.subTest(key=key), self.assertRaises(ValueError):
                ops.enroll_drafts(self.root, {**self.spec, key: value}, self.api)
            self.assertFalse(self.path.exists())

    def test_only_the_current_software_project_is_eligible(self):
        for key, value in [
            ("domain", "other"),
            ("package", {"digest": "old"}),
            ("projects", [dict(project_id="p", current=False)]),
        ]:
            old = self.domain[key]
            self.domain[key] = value
            with self.subTest(key=key), self.assertRaises(ValueError):
                self.enroll()
            self.assertFalse(self.path.exists())
            self.domain[key] = old


if __name__ == "__main__":
    unittest.main()
