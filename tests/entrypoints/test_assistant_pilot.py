"""Reconciliation and signing boundary tests for the external pilot runner."""

import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import Mock

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts/release"))
from assistant_pilot import Request, atomic, authorize, git, sha


class PilotTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.repo = self.root / "repo"
        self.queue = self.root / "queue"
        self.checkout = self.root / "checkout"
        subprocess.run(["git", "init", "-q", self.repo], check=True)
        self.name = "crates/host/src/fixture.rs"
        source = self.repo / self.name
        source.parent.mkdir(parents=True)
        source.write_text("const VALUE: i32 = 1;\n")
        git(self.repo, "add", self.name)
        git(
            self.repo,
            "-c",
            "user.email=fixture@localhost",
            "-c",
            "user.name=Pilot",
            "commit",
            "-m",
            "baseline",
        )
        authorize(
            self.queue,
            self.repo,
            "project",
            "owner",
            "host",
            {self.name: source.read_text()},
        )
        grant = (self.queue / "grant.json").read_bytes()
        self.job = Request(self.queue, "1" * 64)
        self.body = {
            **json.loads(grant),
            "grant": sha(grant),
            "id": self.job.id,
            "change": {"path": self.name, "before": "= 1", "after": "= 2"},
        }
        atomic(self.job.request, self.body)
        self.digest = sha(self.job.request.read_bytes())

    def claim(self):
        return self.job.claim(self.repo, self.checkout, self.digest)

    def test_claim_requires_exact_review_and_live_authority(self):
        with self.assertRaises(ValueError):
            self.job.claim(self.repo, self.checkout, "0" * 64)
        atomic(self.queue / "grant.json", {"expires": 0})
        with self.assertRaises(ValueError):
            self.claim()
        self.assertFalse(self.checkout.exists())

    def test_disconnect_never_reexecutes_a_claim(self):
        self.job.report("claimed", digest=self.digest)
        self.assertEqual(self.claim()["status"], "claimed")
        self.assertFalse(self.checkout.exists())

    def test_lost_status_does_not_reclaim_or_promote(self):
        claim = self.queue / (self.job.id + ".claim")
        claim.touch()
        self.assertEqual(self.claim()["phase"], "claim")
        self.assertFalse(self.checkout.exists())
        claim.unlink()
        candidate = self.claim()["commit"]
        (self.queue / (self.job.id + ".handoff")).touch()
        promote = Mock()
        receipt = self.job.adopt(
            candidate, self.checkout / self.name, Mock(), "old", promote, Mock(), Mock()
        )
        self.assertEqual(receipt["phase"], "handoff")
        promote.assert_not_called()

    def test_revocation_during_review_prevents_switch(self):
        candidate = self.claim()["commit"]

        def revoke(*args):
            atomic(self.queue / "grant.json", {"expires": 0})

        promote = Mock()
        with self.assertRaisesRegex(ValueError, "Revoked"):
            self.job.adopt(
                candidate,
                self.checkout / self.name,
                revoke,
                "old",
                promote,
                Mock(),
                Mock(),
            )
        promote.assert_not_called()

    def test_verification_and_failure_outcome(self):
        result = self.claim()
        self.assertEqual(result, self.claim())
        self.assertIn("= 1", (self.repo / self.name).read_text())
        self.assertIn("= 2", (self.checkout / self.name).read_text())
        driver = Mock(side_effect=OSError("failed startup"))
        restore = Mock(return_value="restored")
        check = Mock(side_effect=ValueError("bad signature"))

        def apply():
            return self.job.adopt(
                result["commit"],
                self.checkout / self.name,
                check,
                "original",
                driver,
                Mock(),
                restore,
            )

        with self.assertRaises(ValueError):
            apply()
        driver.assert_not_called()
        check.side_effect = None
        self.assertEqual(apply()["status"], "rolled_back")
        self.assertEqual(apply()["status"], "rolled_back")
        driver.assert_called_once()
        restore.assert_called_once()
