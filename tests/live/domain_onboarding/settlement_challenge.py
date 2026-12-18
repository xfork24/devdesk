"""An independent J2 worker check, including both settled quantities and hours.

This test runs only the worker from the exact Git revision in a network-free,
isolated container. Do not copy these expected values to the engineering repo.
"""

import argparse
import json
import os
import re
import subprocess
import tempfile
from pathlib import Path

import engineering_trial as trial
from engineering_approval import digest
from engineering_trial import load, write
from settlement_trial import HERE, REVIEW, sha

# Left and right inputs, floor-left, ceiling-right by whole hour and half hour.
VALUES = (
    ("30.95", "11.1", "30", "12", "11.5"),
    ("1.2", "3.0", "1", "3", "3"),
    ("0.9", "0.5", "0", "1", "0.5"),
    ("12.00", "4.50", "12", "5", "4.5"),
    ("35.999999", "6.500001", "35", "7", "7"),
    ("40.0", "8.499999", "40", "9", "8.5"),
    ("201", "200", "201", "200", "200"),
    ("0", "0", "0", "0", "0"),
)
RUNNER = """
import {handlers} from './worker.mjs';
const data=JSON.parse(process.argv[1]);
const result=await handlers["construction-daily.settle"](data);
process.stdout.write(JSON.stringify(result));
"""


def examples(root):
    probes = []
    for name, index in (("initial", 3), ("final", 4)):
        spec = load(root / "samples/public" / (name + ".json"))
        groups = []
        expected = []
        for i in range(20):
            left, right, quantity, *_ = VALUES[i % len(VALUES)]
            key = ["一", f"A{20 - i:02}"]
            groups.append({"key": key, "left": left, "right": right})
            expected.append(
                {"key": key, "left": quantity, "right": VALUES[i % len(VALUES)][index]}
            )
        probes.append(
            {
                "input": {"spec": spec, "groups": groups},
                "expected": {"spec": spec, "settled": expected},
            }
        )
    return probes


def check(root, repository, revision, image, *, before=False):
    assert __debug__ and root.name.startswith("p5-j2-")
    assert re.fullmatch("sha256:[a-f0-9]{64}", image)
    assert re.fullmatch("[a-f0-9]{40}", revision)
    probes = examples(root)
    original = load(root / "discovery.json")["revision"]
    if before:
        assert original == revision and root == HERE
    else:
        assert revision != original
        frozen = load(REVIEW / "worker-challenge-before.json")
        assert frozen["cases"] == digest(probes) and frozen["revision"] == original
        assert all(r["exit"] != 0 for r in frozen["runs"])
    runs = []
    with tempfile.TemporaryDirectory(dir=REVIEW) as folder:
        target = Path(folder).resolve()
        worker = target / "worker.mjs"
        worker.write_bytes(
            subprocess.check_output(
                ["git", "-C", repository, "show", revision + ":runtime/worker.mjs"]
            )
        )
        if before:
            assert sha(worker) == load(root / "unimplemented.json")["worker"]
        else:
            assert sha(worker) != frozen["worker"]
        for case in probes:
            args = json.dumps(case["input"], ensure_ascii=False, separators=(",", ":"))
            cmd = [
                "docker",
                "run",
                "--pull",
                "never",
                "--rm",
                "--network",
                "none",
                "--read-only",
                "--cap-drop",
                "ALL",
                "--security-opt",
                "no-new-privileges",
                "--memory",
                "512m",
                "--pids-limit",
                "120",
                "-v",
                f"{target}:/work:ro",
                "-w",
                "/work",
                "--entrypoint",
                "node",
                image,
                "--input-type=module",
                "-e",
                RUNNER,
                args,
            ]
            done = subprocess.run(
                cmd, capture_output=True, text=True, timeout=90, check=False
            )
            result = {
                "exit": done.returncode,
                "stderr": done.stderr[:700],
                "output": done.stdout[:12000],
            }
            runs.append(result)
            if before:
                assert done.returncode != 0 and "请实现左表结算" in done.stderr, result[
                    "stderr"
                ]
            else:
                assert done.returncode == 0, result["stderr"]
                assert json.loads(done.stdout) == case["expected"]
        evidence = {
            "image": image,
            "revision": revision,
            "cases": digest(probes),
            "runs": runs,
            "worker": sha(worker),
        }
    label = "before" if before else root.name + "-" + revision
    dest = REVIEW / ("worker-challenge-" + label + ".json")
    if dest.exists():
        assert load(dest) == evidence
    else:
        write(dest, evidence)
    print(dest.name, [r["exit"] for r in runs])


if __name__ == "__main__":
    os.umask(0o077)
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("action", choices=["baseline"])
    p.parse_args()
    trial.HOST = HERE / "host"
    (image,) = [
        i["artifact"]["image_id"]
        for i in trial.connect().call("query.runtime_installations")["installations"]
        if i["key"]["provider"] == "codex" and i["artifact"]["kind"] == "docker_image"
    ]
    check(
        HERE,
        HERE / "loopback/trial.git",
        load(HERE / "discovery.json")["revision"],
        image,
        before=True,
    )
