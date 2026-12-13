"""A private shared directory connects the fixture controller and a separate load machine.

Only test identifiers and measurements cross this boundary. Both machines must have
the same checkout, synchronized clocks and independently provisioned Host access.
"""
from hashlib import sha256
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import time
from urllib.parse import urlparse
from uuid import uuid4

DRIVER = Path(__file__).with_name("joint_browser.mjs")


def publish(folder, fixture, origin):
    parsed = urlparse(origin)
    if (parsed.scheme != "https" or parsed.username or parsed.password or not parsed.hostname
            or parsed.path or parsed.query or parsed.fragment):
        raise ValueError("Use a dedicated HTTPS origin without credentials or path")
    manifest = {"origin": origin, "epoch": fixture["epoch"]}
    for name in ("roots", "frontend_roots", "contexts"):
        if name in fixture:
            manifest[name] = [
                {k: r[k] for k in ("project_id", "id", "feature_id", "owner_id", "revision", "write_owner_id") if k in r}
                for r in fixture[name]
            ]
    tmp = folder / "fixture.next"
    tmp.write_text(json.dumps(manifest))
    tmp.replace(folder / "fixture.json")


def digest():
    return sha256(DRIVER.read_bytes() + DRIVER.with_name("joint_schedule.mjs").read_bytes()).hexdigest()


def start_remote(folder, output, values):
    folder = Path(folder)
    request = dict(id=uuid4().hex, driver=digest(), load=values)
    tmp = folder / "request.next"
    tmp.write_text(json.dumps(request))
    tmp.replace(folder / "request.json")
    deadline = time.monotonic() + values[1] + 600
    while not (folder / "done.json").exists():
        if time.monotonic() > deadline:
            raise TimeoutError("Remote load did not finish")
        time.sleep(0.25)
    done = json.loads((folder / "done.json").read_text())
    if request != done["request"]:
        raise ValueError("Unexpected load result")
    for path in folder.glob("browser-*"):
        if path.is_file() and not path.is_symlink() and path.suffix in {".json", ".jsonl", ".log"}:
            shutil.copyfile(path, output / path.name)
    summary = json.loads((output / "browser-summary.json").read_text())
    if [summary["clients"], summary["seconds"]] != values[:2]:
        raise ValueError("Wrong offered load")
    return subprocess.CompletedProcess([], done["code"], "Remote driver " + request["id"], "")


def load(folder):
    if not os.environ.get("DEVDESK_VERIFY_ORIGIN", "").startswith("https://"):
        raise ValueError("Set the independent test origin before connecting")
    request = json.loads((folder / "request.json").read_text())
    if digest() != request["driver"] or (folder / "done.json").exists():
        raise ValueError("Use a matching clean checkout and a new exchange")
    clients, seconds, burst, reconnect = request["load"]
    if not (1 <= clients <= 100 and 10 <= seconds <= 3600):
        raise ValueError("Invalid load")
    with (folder / "driver.lock").open("x") as log:
        code = subprocess.call(["node", str(DRIVER), str(folder / "fixture.json"), str(folder),
                                *map(str, [clients, seconds, burst, reconnect])], stdout=log, stderr=log)
    tmp = folder / "done.next"
    tmp.write_text(json.dumps(dict(request=request, code=code)))
    tmp.replace(folder / "done.json")
    return code


if __name__ == "__main__":
    sys.exit(load(Path(sys.argv[1])))
