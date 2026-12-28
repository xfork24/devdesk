"""The five roles of a handover, each with a key of its own, as the scenarios play them."""

import json
import runpy
import subprocess
import time

from domain_runtime import ROOT

TOOL = runpy.run_path(str(ROOT / "scripts/domain/handover.py"))


def openssl(*args):
    subprocess.run(["openssl", *args], check=True)


class Signers:
    """`psql` reaches the candidate, which has sql/runtime under /tmp/runtime."""

    def __init__(self, home, psql):
        self.home, self.psql = home, psql
        for role, _ in TOOL["STEPS"].values():
            openssl("genpkey", "-algorithm", "ED25519", "-out", home / role)
            openssl("pkey", "-in", home / role, "-pubout", "-out", home / (role + ".pem"))

    def receipt(self, identity, step, *, skip=None, age=0, ttl=90000, **more):
        """What the role of this step says when everything it has to check is in order."""
        _, facts = TOOL["required"](step, identity["mode"])
        now = int(time.time() * 1000) - age
        return {
            "identity": dict(identity),
            "step": step,
            "time_ms": now,
            "valid_until": now + ttl,
            "facts": {name: True for name in facts if name != skip},
            "evidence_digest": "0" * 64,
            **({"settlements": []} if step == 4 else {}),
            **more,
        }

    def apply(self, receipt, *, damaged=False, times=1):
        role, _ = TOOL["STEPS"][receipt["step"]]
        path = self.home / "proof.json"
        path.write_text(json.dumps(receipt))
        signature = str(path) + ".sig"
        key = self.home / role
        openssl("pkeyutl", "-sign", "-rawin", "-inkey", key, "-in", path, "-out", signature)
        if damaged:
            path.write_text(path.read_text() + " ")
        for _ in range(times):
            TOOL["apply"](path, self.home, "/tmp/runtime/handover.sql", self.psql)
