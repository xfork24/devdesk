"""What a real operator has ready before a request is accepted, without the outside world.

- `environment` puts a `gh` that answers for one account and a `docker` that keeps prepared
  Harness images in a directory first on PATH. Everything else reaches the real Docker.
  It also makes the key that signs what this Host builds, in `DEVDESK_DOMAIN_SIGN_KEY`.
- `trust_publisher` registers that key, as an operator does once.
- `prepare_images` and `delegate_project` then use the product's own commands: prepare the
  images of the Harnesses a package's default Agents use, and open a project that accepts
  delegated work.

Nothing here changes what the Host checks. The `gh` stand-in answers reads only and fails on
any other call, so a test that would write to GitHub stops. Of the account's repositories only
those named `existing-…` exist.
"""
import json
import os
import shutil
import subprocess
import sys
import zipfile
from pathlib import Path
from uuid import uuid4

ACCOUNT = "fixture-operator"
SIGNER = Path(__file__).resolve().parents[2] / "sdk/domain/lib/sign.mjs"

GH = r'''
import json, os, sys
args = sys.argv[1:]
assert args[:3] == ["api", "--hostname", "github.com"], args
rest = args[3:]
method, body = "GET", False
while rest and rest[0].startswith("--") and rest[0] != "--jq":
    if rest[0] == "--method":
        method = rest[1]
    rest = rest[2:]
assert method == "GET", ("the GitHub stand-in never writes", args)
endpoint = rest[0]
if endpoint == "user":
    print(ACCOUNT if "--jq" in rest else json.dumps({"login": ACCOUNT}))
elif endpoint.startswith(f"repos/{ACCOUNT}/existing-"):
    print(json.dumps({"sha": "a" * 40} if "/commits/" in endpoint else {
        "full_name": endpoint.removeprefix("repos/"), "default_branch": "main",
        "permissions": {"push": True}}))
elif endpoint.startswith("repos/") or endpoint.startswith("orgs/"):
    print(json.dumps({"message": "Not Found", "status": "404"}))
    print("gh: Not Found (HTTP 404)", file=sys.stderr)
    sys.exit(1)
else:
    raise SystemExit(f"unexpected GitHub call: {args}")
'''

DOCKER = r'''
import hashlib, json, os, sys
from pathlib import Path
store, args = Path(STORE), sys.argv[1:]
def entry(reference):
    return store / hashlib.sha256(reference.encode()).hexdigest()
def save(image):
    for reference in [image["id"], *image["tags"]]:
        entry(reference).write_text(json.dumps(image))
def answer():
    """The first handshake of each Harness protocol, as its installation check reads it."""
    for line in sys.stdin:
        frame = json.loads(line)
        if "id" not in frame:
            continue
        if frame.get("type") == "get_state":
            reply = {"type": "response", "id": frame["id"], "success": True,
                     "data": {"sessionId": "probe"}}
        else:
            result = {"thread": {"id": "probe"}, "protocolVersion": 1,
                      "agentCapabilities": {"loadSession": True, "mcpCapabilities": {"http": True}}}
            reply = {"id": frame["id"], "result": result}
            if "jsonrpc" in frame:
                reply["jsonrpc"] = "2.0"
        print(json.dumps(reply), flush=True)
if args[:1] == ["build"]:
    label = args[args.index("--label") + 1]
    digest = "sha256:" + hashlib.sha256(label.encode()).hexdigest()
    arch = {"arm64": "arm64", "aarch64": "arm64"}.get(os.uname().machine, "amd64")
    save({"id": digest, "os": "linux", "arch": arch, "labels": dict([label.split("=", 1)]), "tags": []})
    print(digest)
elif args[:2] == ["image", "inspect"] and entry(args[-1]).exists():
    print(entry(args[-1]).read_text())
elif args[:2] == ["image", "inspect"] and args[-1].startswith("devdesk/managed-"):
    sys.exit(1)  # Only images prepared here count, not ones the developer happens to have.
elif args[:2] == ["image", "tag"] and entry(args[2]).exists():
    image = json.loads(entry(args[2]).read_text())
    image["tags"] = sorted({*image["tags"], args[3]})
    save(image)
elif args[:1] == ["run"] and any(value.startswith("devdesk-probe-") for value in args):
    assert any(entry(value).exists() for value in args), args
    answer()
elif args[:1] == ["rm"] and args[-1].startswith("devdesk-probe-"):
    pass
else:
    os.execv(REAL, [REAL, *args])
'''


def environment(directory: Path) -> dict[str, str]:
    """The variables a Host needs to find the stand-ins."""
    tools = directory / "operator-tools"
    store = directory / "operator-images"
    tools.mkdir(parents=True)
    store.mkdir()
    real = shutil.which("docker")
    assert real, "Docker is required to run package handlers"
    for name, body, values in [
        ("gh", GH, {"ACCOUNT": ACCOUNT}),
        ("docker", DOCKER, {"STORE": str(store), "REAL": real}),
    ]:
        constants = "".join(f"{key} = {value!r}\n" for key, value in values.items())
        path = tools / name
        path.write_text(f"#!{sys.executable}\n{constants}{body}")
        path.chmod(0o755)
    return {"PATH": f"{tools}{os.pathsep}{os.environ['PATH']}", "DEVDESK_GITHUB_LOCAL_AUTH": "cli",
            "DEVDESK_DOMAIN_SIGN_KEY": str(signing_key(tools))}


def signing_key(directory: Path) -> Path:
    """A new publisher key; its public half stands next to it."""
    script = (f"import({json.dumps(SIGNER.as_uri())}).then(({{ generateKeyPair }}) => "
              "console.log(JSON.stringify(generateKeyPair())))")
    made = json.loads(subprocess.run(["node", "-e", script], check=True, capture_output=True).stdout)
    private = directory / "publisher.pem"
    private.write_text(made["privateKeyPem"])
    private.chmod(0o600)
    private.with_suffix(".pub").write_text(made["publicKeyBase64"])
    return private


def publisher(directory: Path) -> dict[str, str]:
    """What `domain.trust.add` takes for the key `environment` made in this directory."""
    public = (directory / "operator-tools" / "publisher.pub").read_text()
    return {"key_id": "operator-site", "publisher": "Operator Site", "public_key": public}


def trust_publisher(client, directory: Path) -> None:
    client.call("domain.trust.add", **publisher(directory))


def launcher(host: Path, directory: Path) -> Path:
    """`host` as a command that sees the stand-ins, for starters that clean the environment."""
    import shlex

    script = directory / "operator-host"
    exports = "".join(f"export {key}={shlex.quote(value)}\n"
                      for key, value in environment(directory).items())
    script.write_text(f'#!/bin/sh\n{exports}exec {shlex.quote(str(host))} "$@"\n')
    script.chmod(0o755)
    return script


def harnesses(archive: Path) -> set[str]:
    """The Harness providers of a package's default Agents, read from their identities."""
    with zipfile.ZipFile(archive) as package:
        records = {}
        for name in package.namelist():
            if name.startswith("configurations/") and name.endswith(".json"):
                row = json.loads(package.read(name))
                if isinstance(row, dict) and row.get("type") in ("agent", "capability"):
                    records[f"{row['identity']}:{row['revision']}"] = row
        bindings = json.loads(package.read("configurations/defaults.json"))["role_agent_bindings"]
    found = set()
    for agent in bindings.values():
        if agent in records:
            harness = records[records[agent]["capability_ref"]]["harness_ref"]
            found.add(harness.removeprefix("builtin-harness-").split("-")[0])
    return found


def prepare_images(client, *archives: Path) -> None:
    for provider in sorted(set().union(*map(harnesses, archives))):
        client.call("runtime.prepare", provider=provider)


def delegate_project(client, archive: Path, install, activate) -> str:
    """Enables the package that accepts delegated work and opens one project of it."""
    epoch = activate(client, install(client, archive))
    return client.call("domain.project.create", epoch=epoch, title="承接研发",
                       command_id=uuid4().hex)["id"]


if __name__ == "__main__":  # For the browser fixtures: one JSON answer per call.
    command, *paths = sys.argv[1:]
    answers = {"environment": lambda: environment(Path(paths[0])),
               "publisher": lambda: publisher(Path(paths[0])),
               "harnesses": lambda: sorted(set().union(*map(harnesses, map(Path, paths))))}
    print(json.dumps(answers[command]()))
