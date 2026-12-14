"""Offline checks for an opt-in private, one-restart test lease."""

import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import Mock, patch
from zipfile import ZipFile

import rsi_host as host


class Restart(unittest.TestCase):
    def test_cannot_inherit_a_binding_created_by_another_driver(self):
        for resume, release in [(True, True), (False, False)]:
            args = SimpleNamespace(
                allow_bound_restart=True, resume=resume, release_credentials=release
            )
            with self.assertRaises(ValueError):
                host.start(None, args)

    def exercise(self, change):
        with tempfile.TemporaryDirectory() as scratch:
            root = Path(scratch)
            out = root / "temporary"
            binary = root / "host"
            binary.write_bytes(b"single fixed revision")
            archive = root / "archive.zip"
            with ZipFile(archive, "w"):
                pass
            args = SimpleNamespace(
                allow_bound_restart=True,
                rotate_test_operator=change in ("rotate", "same_endpoint"),
                resume=False,
                release_credentials=True,
                archive=archive,
                host=binary,
                credentials=None,
                auth=root / "fake",
                seconds=30,
            )
            children = []
            operators = []

            def popen(*a, **kwargs):
                child = Mock(pid=1200 + len(children))
                child.poll.return_value = None
                children.append(child)
                operators.append(kwargs["env"].get("DEVDESK_OPERATOR_ID"))
                if change == "launch" and len(children) == 2:
                    child.poll.return_value = 1
                else:
                    suffix = 1 if change == "rotate" and len(children) == 2 else 0
                    kwargs["stdout"].write(f"http://127.0.0.1:{12345 + suffix}")
                    kwargs["stdout"].flush()
                flag = "restart" if len(children) == 1 else "stop"
                (out / flag).touch()
                return child

            def rpc(method, *a):
                ref = "lease"
                if change == "binding" and len(children) == 2:
                    ref = "other"
                return {
                    "domain.review": {"review_digest": "review"},
                    "domain.install": {"digest": "package"},
                    "query.domain.active": {"epoch": 1},
                    "domain.activate": {},
                    "query.workspace": {"data_root": str(out / "data/core")},
                    "credentials.status": {"configured": True, "reference": ref},
                }[method]

            def configure(client, root, credentials, harnesses, temporary, **kwargs):
                temporary.append("lease")

            def stop(child, cleanup):
                child.poll.return_value = 0
                if cleanup:
                    cleanup()

            session_cleanup = Mock()
            with (
                patch.object(host.subprocess, "Popen", side_effect=popen),
                patch.object(
                    host, "Client", return_value=Mock(rpc=Mock(side_effect=rpc))
                ),
                patch.object(host, "install_probe_auth", return_value=session_cleanup),
                patch.object(host, "stop_probe_host", side_effect=stop),
                patch.object(
                    host.rsi_credentials, "validate", return_value=("dummy", "dsh-fake")
                ),
                patch.object(
                    host.rsi_credentials, "configure", side_effect=configure
                ) as create,
                patch.object(host.rsi_credentials, "cleanup") as clear,
                patch.object(host.time, "sleep"),
                patch.dict(host.os.environ, {"DEVDESK_VERIFY_ACCESS_TOKEN": ""}),
            ):
                if change and change != "rotate":
                    with self.assertRaises((ValueError, RuntimeError)):
                        host.start(out, args)
                else:
                    host.start(out, args)
                self.assertEqual(len(children), 2)
                if args.rotate_test_operator:
                    self.assertEqual(operators, ["proof-origin", "proof-replacement"])
                self.assertTrue(all(child.poll() is not None for child in children))
                create.assert_called_once()
                clear.assert_called_once_with(out, ["lease"])
                session_cleanup.assert_called_once()
                self.assertFalse((out / "ready.json").exists())

    def test_original_binding_is_created_and_retired_once(self):
        self.exercise(None)

    def test_replacement_child_failure_or_binding_drift_still_cleans_up(self):
        self.exercise("launch")
        self.exercise("binding")

    def test_operator_exchange_requires_independent_bootstrap(self):
        self.exercise("rotate")
        self.exercise("same_endpoint")
        args = SimpleNamespace(rotate_test_operator=True, allow_bound_restart=True)
        with (
            patch.dict(host.os.environ, {"DEVDESK_VERIFY_ACCESS_TOKEN": "shared"}),
            self.assertRaisesRegex(ValueError, "bootstrap"),
        ):
            host.start(None, args)


if __name__ == "__main__":
    unittest.main()
