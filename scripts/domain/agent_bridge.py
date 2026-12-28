"""Pi or isolated Linux OCI turn adapter for a trusted DevDesk control client.

Only JSON input and the configured role prompt cross into Pi. The caller keeps
the grant and dispatches explicitly whitelisted tool names. No automatic paid
retry, filesystem tools, extensions or prior Pi transcript.
"""

import json
import os
import shutil
import subprocess
import tempfile
import time
import uuid
from pathlib import Path

PROFILE = """
(version 1)
(allow default)
(deny file-read-data (vnode-type REGULAR-FILE))
(allow file-read-data (subpath "/System") (subpath "/usr") (subpath "/bin")
    (subpath "/opt/homebrew/Cellar") (subpath "/private/etc/ssl") (subpath "/opt/homebrew/etc/openssl@4") (subpath "/opt/homebrew/etc/ca-certificates")
    (literal "/private/etc/hosts") (literal "/private/etc/resolv.conf"))
(deny file-write*)
(allow file-read-data file-read* (subpath (param "PI_BIN")) (subpath (param "PI_INSTALL"))
    (subpath (param "PI_NODE")) (literal (param "AUTH"))
    (literal (param "SETTINGS")) (literal (param "TRUST")) (literal (param "MODELS")))
(allow file-read-data file-read* file-write* (subpath (param "TEMP"))
    (subpath (param "SETTINGS_LOCK")) (subpath (param "TRUST_LOCK")) (subpath (param "AUTH_LOCK")) (literal "/dev/null"))
"""


def run_pi(model, prompt, data, timeout):
    """Limit local file visibility. Pi still needs its model endpoint and auth."""
    launcher = shutil.which("sandbox-exec")
    binary = shutil.which("pi")
    if not launcher or not binary:
        raise RuntimeError("Pi requires a configured local sandbox")
    home = Path.home().resolve()
    pi = home / ".pi/agent"
    binary = Path(binary).resolve()
    with tempfile.TemporaryDirectory(prefix="pi-round-") as sandbox:
        paths = {
            "TEMP": Path(sandbox).resolve(),
            "PI_BIN": binary.parent,
            "PI_INSTALL": pi / "install",
            "PI_NODE": home / ".local/share/pi-node",
            "TRUST": pi / "trust.json",
            "TRUST_LOCK": pi / "trust.json.lock",
            "AUTH": pi / "auth.json",
            "SETTINGS": pi / "settings.json",
            "SETTINGS_LOCK": pi / "settings.json.lock",
            "MODELS": pi / "models-store.json",
            "AUTH_LOCK": pi / "auth.json.lock",
        }
        command = [launcher]
        for key, value in paths.items():
            command.extend(["-D", f"{key}={value}"])
        command.extend(
            [
                "-p",
                PROFILE,
                str(binary),
                "--print",
                "--no-session",
                "--no-tools",
                "--no-mcp",
                "--no-extensions",
                "--no-skills",
                "--no-prompt-templates",
                "--no-context-files",
                "--model",
                model,
                "--system-prompt",
                prompt,
            ]
        )
        # stdin keeps even the synthetic service input out of process listings.
        result = subprocess.run(
            command,
            check=False,
            input=json.dumps(data),
            cwd=sandbox,
            text=True,
            env={
                "PATH": os.environ["PATH"],
                "HOME": str(home),
                "TMPDIR": sandbox,
                "LANG": "en_US.UTF-8",
            },
            timeout=timeout,
            capture_output=True,
        )
        if result.returncode or len(result.stdout) > 16384:
            raise RuntimeError(
                f"Pi turn failed ({result.returncode}), reconcile the grant"
            )
        return json.loads(
            result.stdout.strip().removeprefix("```json").removesuffix("```")
        )


def run_container(image, model, prompt, data, timeout):
    """Run a pinned offline model image with no host mounts, keys or egress."""
    import re

    if not re.fullmatch(r"sha256:[0-9a-f]{64}", image):
        raise ValueError("immutable local image ID required")
    name = "devdesk-agent-" + uuid.uuid4().hex
    cmd = [
        "docker",
        "run",
        "--pull=never",
        "--name",
        name,
        "--rm",
        "-i",
        "--user=65534:65534",
        "--network=none",
        "--read-only",
        "--security-opt=no-new-privileges",
        "--cap-drop=ALL",
        "--pids-limit=64",
        "--memory=512m",
        "--cpus=1",
        "--tmpfs=/tmp:rw,noexec,nosuid,size=16m",
        "--log-driver=none",
        image,
    ]
    payload = json.dumps({"model": model, "prompt": prompt, "input": data}).encode()
    if len(payload) > 1048576:
        raise ValueError("turn too large")
    try:
        with tempfile.TemporaryFile() as output:
            proc = subprocess.run(
                cmd,
                input=payload,
                stdout=output,
                stderr=subprocess.DEVNULL,
                timeout=timeout,
                check=False,
            )
            if proc.returncode or output.tell() > 16384:
                raise RuntimeError("isolated inference failed, reconcile the grant")
            output.seek(0)
            return json.load(output)
    except subprocess.TimeoutExpired:
        subprocess.run(
            ["docker", "rm", "-f", name], check=False, capture_output=True, timeout=10
        )
        raise


def offered(definitions):
    """What a model has to know to ask for a tool: the very schema the service checks with."""
    lines = [
        'To use a tool, answer with JSON only: {"tool": NAME, "parameters": {...}}. Parameters '
        "have to fit the schema. A person decides about every write, so it may be refused."
    ]
    for tool in definitions:
        about = {k: tool[k] for k in ("name", "description", "parameters")}
        lines.append(json.dumps(about, ensure_ascii=False))
    return "\n".join(lines)


class Turn:
    """One live grant. Rebuild from a new claim after each handoff."""

    def __init__(self, rpc, request_id, claim):
        self.rpc, self.claim = rpc, claim
        self.scope = {
            "request_id": request_id,
            "round_id": claim["round_id"],
            "grant": claim["grant"],
        }

    def ask(self, prompt, data, tools=()):
        """`tools`: the names of the tools the model may choose in this answer."""
        known = {tool["name"]: tool for tool in self.claim.get("tool_definitions", ())}
        chosen = [known[name] for name in tools]
        left = (self.claim["until"] / 1000) - time.time() - 1
        if left <= 0:
            raise RuntimeError("agent grant expired")
        skill = self.claim.get("skill")
        if skill:
            if skill["role"] != self.claim["role"]:
                raise RuntimeError("skill scope mismatch")
            prompt += "\n" + skill["instructions"]
        if chosen:
            prompt += "\n" + offered(chosen)
        if image := os.environ.get("DEVDESK_AGENT_OCI"):
            if self.claim["model"] != "oci/" + image:
                raise ValueError("model binding does not match image")
            return run_container(
                image, self.claim["model"], prompt, data, min(left, 100)
            )
        return run_pi(self.claim["model"], prompt, data, min(left, 100))

    def call(self, method, **params):
        return self.rpc(
            "agent." + method,
            "worker",
            **{"command_id": uuid.uuid4().hex, **self.scope, **params},
        )

    def use(self, tool, parameters=None, command_id=None):
        """Asks for a tool, or for what has become of it. The same parameters are the same call.

        A write answers with `status`: awaiting_approval, rejected (with `reason`) or committed.
        A refusal of the parameters raises in `rpc`, and its message says what to change.
        """
        given = {} if parameters is None else {"parameters": parameters}
        if command_id:
            given["command_id"] = command_id
        return self.call("tool", tool=tool, **given)

    def save(self, message, context):
        return self.call(
            "checkpoint", turn=self.claim["turn"], message=message, context=context
        )

    def release(self, checkpoint):
        result = self.call("yield", **checkpoint)
        self.scope.clear()
        return result
