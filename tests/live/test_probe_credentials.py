"""The isolated Host must not retain copied login data or remove unrelated files."""

import fcntl
import json
import os
import sys
import tempfile
import time
import unittest
from pathlib import Path
from unittest.mock import patch
from uuid import uuid4

sys.path.insert(0, str(Path(__file__).resolve().parent / "domain_onboarding"))
import probe_credentials as probe


class ProbeCleanup(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        root = Path(folder.name).resolve()
        self.enterContext(patch.object(probe, "TRIALS", root / "trials"))
        self.out = probe.TRIALS / "private-test" / "host"
        self.out.mkdir(mode=0o700, parents=True)
        for name in ("host.log", "sources.json", "active.json"):
            (self.out / name).touch()
        self.core = self.out / "data/core"
        self.core.mkdir(parents=True)
        (self.core / ".devdesk-dataset").write_text("devdesk-profile-runtime-v2\n")
        self.lock = self.core / ".devdesk.lock"
        self.lock.touch()
        self.state = (
            self.out
            / "data/probe/projects"
            / str(uuid4())
            / "execution/sessions"
            / str(uuid4())
            / "state"
        )
        self.session = self.state / "codex/auth.json"
        self.session.parent.mkdir(parents=True)
        self.auth = root / "auth.json"
        self.auth.write_text(json.dumps({"tokens": {"account_id": "probe-owner"}}))
        self.session.write_bytes(self.auth.read_bytes())
        self.session.chmod(0o600)

    def test_scoped_and_repeatable(self):
        pi = self.state / "pi/auth.json"
        pi.parent.mkdir()
        pi.write_text("{}")
        pi.chmod(0o600)
        other = self.out / "auth.json"
        other.write_bytes(self.auth.read_bytes())
        self.assertEqual(
            probe.clean_session_credentials(
                self.out, self.auth, created_after_ns=time.time_ns() + 1000
            ),
            0,
        )
        self.assertEqual(probe.clean_session_credentials(self.out, self.auth), 2)
        self.assertEqual(probe.clean_session_credentials(self.out, self.auth), 0)
        self.assertFalse(pi.exists() or self.session.exists())
        self.assertEqual(self.auth.read_bytes(), other.read_bytes())

    def test_refuse_live_or_outside_trial(self):
        with self.lock.open("rb+") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            with self.assertRaises(BlockingIOError):
                probe.clean_session_credentials(self.out, self.auth)
        (self.out / "ready.json").touch()
        for path in [self.out, probe.TRIALS.parent, self.out / "../host"]:
            with self.assertRaises(ValueError):
                probe.clean_session_credentials(path, self.auth)
        self.assertTrue(self.session.exists())

    def test_dsh_only_removes_the_managed_grant(self):
        path = self.state / "dsh/.credentials.yaml"
        path.parent.mkdir()
        grant = (
            "version: 1\nrecords:\n  client-connection/browser-session:\n"
            "    kind: grant\n    payload:\n      version: 1\n"
            "      secret: " + "x" * 43 + "\n"
        )
        for invalid in (
            grant + "  user/provider: {}\n",
            grant.replace("browser-session", "other-session"),
            grant.replace("kind: grant", "kind: api-key"),
            grant.replace("x" * 43, "short"),
        ):
            path.write_text(invalid)
            path.chmod(0o600)
            with self.assertRaises(ValueError):
                probe.clean_session_credentials(self.out, self.auth)
            self.assertEqual(path.read_text(), invalid)
            self.assertTrue(self.session.exists())
        path.write_text(grant)
        self.assertEqual(probe.clean_session_credentials(self.out, self.auth), 2)
        self.assertFalse(path.exists())

    def test_refuse_changed_account_links_and_other_login(self):
        self.session.write_text(json.dumps({"tokens": {"account_id": "different"}}))
        with self.assertRaises(ValueError):
            probe.clean_session_credentials(self.out, self.auth)
        self.session.unlink()
        self.session.symlink_to(self.auth)
        with self.assertRaises(ValueError):
            probe.clean_session_credentials(self.out, self.auth)
        self.session.unlink()
        os.link(self.auth, self.session)
        with self.assertRaises(ValueError):
            probe.clean_session_credentials(self.out, self.auth)
        self.session.unlink()
        self.session.parent.rmdir()
        self.session.parent.symlink_to(self.auth.parent)
        with self.assertRaises(ValueError):
            probe.clean_session_credentials(self.out, self.auth)
        self.assertTrue(self.auth.exists())
