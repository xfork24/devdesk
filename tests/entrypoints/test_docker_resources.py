"""Real Docker lifecycle checks. Only use volumes and containers created here."""
import contextlib
import json
import os
from pathlib import Path
import subprocess
import sys
import unittest
import uuid

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts/domain"))
from docker_resources import DATABASE, clean, docker, inspect, lease, registry

IMAGE = "postgres:17-alpine"


def start(flags):
    return docker("run", "--rm", "--network=none", "-d", *flags, IMAGE, "sleep", "300")


def run_id(flags):
    return Path(flags[flags.index("--cidfile") + 1]).parent.name


class Resources(unittest.TestCase):
    def test_interrupted_owner_and_parallel_run(self):
        # A normal exception would exercise finally. Kill the owner without unwinding.
        with lease("postgres", DATABASE) as active:
            live = start(active)
            with self.assertRaisesRegex(ValueError, "active"):
                clean(run_id(active))
            raw = subprocess.check_output([sys.executable, __file__, "crash"], text=True)
            run, ident, volume = raw.strip().split()
            directory = registry() / run
            cid = directory / "cid"
            try:
                # An ID of a different DevDesk run must be rejected too.
                cid.write_text(live)
                with self.assertRaisesRegex(ValueError, "unverified"):
                    clean(run)
                cid.write_text(ident)
                # A different container using the orphan's volume protects both.
                with lease("postgres", DATABASE) as peer:
                    start([*peer, "--mount", f"type=volume,src={volume},dst=/shared,readonly"])
                    with self.assertRaisesRegex(ValueError, "another container"):
                        clean(run)
                self.assertIsNotNone(inspect("container", ident))
                self.assertIsNotNone(inspect("container", live))
            finally:
                cid.write_text(ident)
                clean(run)
            self.assertIsNone(inspect("volume", volume))
            self.assertIsNone(inspect("container", ident))
            self.assertFalse(directory.exists())
        self.assertIsNone(inspect("container", live))

    def test_no_name_fallback_or_foreign_volume(self):
        run = uuid.uuid4().hex
        other = docker("volume", "create", "--label=devdesk.managed-by=fixture")
        with contextlib.ExitStack() as stack:
            stack.callback(docker, "volume", "rm", other)
            foreign = start(["--name", "devdesk-" + run, "--tmpfs", DATABASE])
            stack.callback(docker, "rm", "-f", foreign)
            with self.assertRaises(FileNotFoundError):
                clean(run)
            directory = registry() / run
            directory.mkdir(mode=0o700)
            stack.callback(directory.rmdir)
            owner, receipt = directory / "owner", directory / "volume-0"
            stack.callback(owner.unlink, missing_ok=True)
            stack.callback(receipt.unlink, missing_ok=True)
            owner.write_text("postgres")
            receipt.write_text(json.dumps([other, DATABASE, inspect("volume", other)[1]]))
            with self.assertRaisesRegex(ValueError, "unverified"):
                clean(run)
            self.assertIsNotNone(inspect("container", foreign))
            self.assertIsNotNone(inspect("volume", other))


if __name__ == "__main__":
    if sys.argv[1:] == ["crash"]:
        with lease("postgres", DATABASE) as flags:
            run = run_id(flags)
            ident = start(flags)
            volume = json.loads((registry() / run / "volume-0").read_text())[0]
            print(run, ident, volume, flush=True)
            os._exit(0)
    unittest.main()
