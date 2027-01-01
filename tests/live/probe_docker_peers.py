"""Two independent Docker Hosts with real native peers and mutually authenticated TLS."""
import argparse
import base64
import hashlib
import http.client
import json
import os
from pathlib import Path
import secrets
import shutil
import socket
import subprocess
import time
import sys
from contextlib import ExitStack
from uuid import uuid4

from client import Client
from delivery_target import install_probe_auth

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts/domain"))
from docker_resources import lease


def save(path, value):
    path.write_text(json.dumps(value, ensure_ascii=False, indent=2) + "\n")


def run(*args, **kwargs):
    completed = subprocess.run(args, capture_output=True, text=True, **kwargs)
    if completed.returncode:
        # Docker arguments may contain a private access token. Never put the
        # command or stderr (which can echo arguments) in the exception.
        raise RuntimeError(f"{args[0]} operation failed with exit code {completed.returncode}")
    return completed.stdout.strip()


def port():
    with socket.socket() as listener:
        listener.bind(("127.0.0.1", 0))
        return listener.getsockname()[1]


def authenticated(url, key, project=None):
    previous = os.environ.get("DEVDESK_VERIFY_ACCESS_TOKEN")
    os.environ["DEVDESK_VERIFY_ACCESS_TOKEN"] = key
    try:
        deadline = time.monotonic() + 60
        while True:
            try:
                return Client(url, project=project, timeout=1250)
            except (http.client.RemoteDisconnected, ConnectionResetError):
                if time.monotonic() >= deadline:
                    raise
                time.sleep(.2)
    finally:
        if previous is None:
            os.environ.pop("DEVDESK_VERIFY_ACCESS_TOKEN", None)
        else:
            os.environ["DEVDESK_VERIFY_ACCESS_TOKEN"] = previous


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--image", required=True)
    parser.add_argument("--auth", type=Path, required=True)
    parser.add_argument("--provider", choices=["codex", "pi"], default="codex")
    parser.add_argument("--env-file", type=Path, help="Private debug-Host credential file for the selected real provider")
    parser.add_argument("--model-ref", help="Model revision for the selected provider")
    parser.add_argument("--credential", default="DEEPSEEK_API_KEY",
                        help="Name of the key in --env-file that the Pi model needs")
    parser.add_argument("--container-trust", action="store_true",
                        help="Explicit stock Codex container-trust profile; does not test confined-tool permissions")
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    out = args.out.resolve()
    out.mkdir(parents=True, mode=0o700)
    assert args.image.startswith("sha256:")
    network = "devdesk-teams-" + uuid4().hex[:10]
    subnet = "172.29.66"
    names, sites = [], []
    leases = ExitStack()
    result = {"passed": False, "boundary": "Two containers and independent stores/keys; shared physical Docker VM",
              "image": args.image, "model": args.model_ref, "container_trust": args.container_trust, "checks": []}
    try:
        run("docker", "network", "create", "--subnet", subnet + ".0/24", network)
        ca = out / "ca"
        ca.mkdir(mode=0o700)
        run("openssl", "req", "-x509", "-nodes", "-newkey", "rsa:2048", "-days", "2",
            "-keyout", str(ca / "ca.key"), "-out", str(ca / "ca.crt"), "-subj", "/CN=RoadmapDockerCA")
        keys = json.loads(run("node", "--input-type=module", "-e", """
          import {randomBytes,createPrivateKey,createPublicKey} from 'node:crypto';
          console.log(JSON.stringify([0,1].map(()=>{
            const seed=randomBytes(32), key=createPrivateKey({key:Buffer.concat([Buffer.from('302e020100300506032b657004220420','hex'),seed]),format:'der',type:'pkcs8'});
            return {seed:seed.toString('base64'),public:createPublicKey(key).export({format:'der',type:'spki'}).subarray(-32).toString('base64')};
          })));
        """))
        for index in range(2):
            root = out / str(index)
            root.mkdir(mode=0o700)
            private = root / "private"
            private.mkdir(mode=0o700)
            shutil.copy2(ca / "ca.crt", private / "ca.crt")
            (private / "ext").write_text(f"basicConstraints=CA:FALSE\nsubjectAltName=DNS:peer-{index}.test\nextendedKeyUsage=serverAuth,clientAuth\n")
            run("openssl", "req", "-nodes", "-newkey", "rsa:2048", "-keyout", str(private / "peer.key"),
                "-out", str(private / "request"), "-subj", f"/CN=peer-{index}.test")
            run("openssl", "x509", "-req", "-in", str(private / "request"), "-CA", str(ca / "ca.crt"),
                "-CAkey", str(ca / "ca.key"), "-set_serial", str(index + 1), "-extfile", str(private / "ext"),
                "-days", "2", "-out", str(private / "peer.crt"))
            (private / "peer.key").chmod(0o600)
            config = private / "link.json"
            save(config, {"listen_port": 4318, "peer_port": 4318, "signing_seed": keys[index]["seed"],
                          "peer_public_key": keys[1-index]["public"], "network": {
                              "listen_address": f"{subnet}.{index+11}", "peer_address": f"{subnet}.{12-index}",
                              "peer_name": f"peer-{1-index}.test", "ca": "ca.crt", "certificate": "peer.crt", "key": "peer.key"}})
            config.chmod(0o600)
            token = secrets.token_hex(32)
            (private / "access.key").write_text(token)
            (private / "access.key").chmod(0o600)
            credential_args = []
            if args.provider == "pi":
                assert args.env_file
                selected = [line for line in args.env_file.read_text().splitlines()
                            if line.split("=", 1)[0].strip().replace("-", "_").upper() == args.credential]
                assert len(selected) == 1
                credentials = private / "provider.env"
                credentials.write_text(selected[0] + "\n")
                credentials.chmod(0o600)
                credential_args = ["-e", "DEVDESK_ENV_FILE=" + str(credentials)]
            http_port = port()
            name = f"{network}-{index}"
            ident = run(
                "docker", "run", *leases.enter_context(lease("peer")), "-d", "--name", name,
                "--network", network, "--ip", f"{subnet}.{index+11}",
                "--cpus=1", "--memory=1g", "--add-host", "host.docker.internal:host-gateway",
                "--mount", f"type=bind,source={root},target={root}",
                "--mount", "type=bind,source=/var/run/docker.sock,target=/var/run/docker.sock",
                "-p", f"127.0.0.1:{http_port}:4317", "-e", "DEVDESK_ACCESS_TOKEN=" + token,
                "-e", "DEVDESK_PEER_LINK=" + str(config), "-e", "DEVDESK_RUNTIME_CACHE=" + str(root / "runtime"),
                *credential_args, args.image, "--data", str(root / "data"), "--host", "0.0.0.0", "--port", "4317",
                "--public-url", f"http://127.0.0.1:{http_port}")
            names.append((name, ident))
            url = f"http://127.0.0.1:{http_port}"
            client = authenticated(url, token)
            if args.provider == "codex":
                leases.callback(install_probe_auth(root / "data", args.auth.resolve()))
            project = client.command("project.create", payload={"title": "Docker peer basic acceptance"})["id"]
            client.project = project
            client.rpc("runtime.prepare", {"provider": args.provider})
            if args.provider in ("codex", "pi"):
                resources = client.rpc("query.permission_resources")
                row = next(row for row in resources["targets"]
                           if row["target"]["revision_id"] == ("builtin-harness-pi-managed:2" if args.provider == "pi"
                                                               else "builtin-harness-codex-managed:2"))
                save(root / "permission-before.json", row)
                binding = row.get("active")
                selected = client.command("permission.bindings.apply", payload={"bindings": [{
                    "target": row["target"], "permission_revision_id": ("builtin-permission-harness-read-only:2"
                        if args.provider == "pi" else "builtin-permission-harness-full-access:2" if args.container_trust
                        else "builtin-permission-harness-read-only:2"),
                    "expected_revision": binding["revision"] if binding else 0}]})
                save(root / "permission-selection.json", selected)
                sandbox = next(row for row in resources["targets"]
                               if row["target"]["revision_id"] == "builtin-sandbox-docker:5")
                active = sandbox.get("active")
                client.command("permission.bindings.apply", payload={"bindings": [{
                    "target": sandbox["target"], "permission_revision_id": "builtin-permission-sandbox-read-only:1",
                    "expected_revision": active["revision"] if active else 0}]})
            role = client.command("role.create", payload={"name": "Acceptance peer", "data": {"instructions":
                "You are a native peer for basic communication acceptance. Never change files or use shell. "
                "Use devdesk_agent_message for peer communication. On an incoming question, answer with ACK and reply_to its message_id. "
                "On a delegation containing DECLINE, reject it. Otherwise accept the delegation. "
                "When the accepted work is dispatched, emit result with text BASIC_RESULT and the original delegation ID as reply_to. "
                "An ordinary answer/result needs no reply. Follow explicit user send requests exactly. "
                "For initialization reply READY without tools. Never invent authorizations."}})["id"]
            capability = client.command("capability.create", payload={"name": "Native peer capability",
                "model_ref": args.model_ref or ("builtin-model-gpt-6-2-sol-high:1" if args.provider == "codex"
                                                else "builtin-model-deepseek-flash:1"),
                "harness_ref": "builtin-harness-codex-managed:2" if args.provider == "codex" else "builtin-harness-pi-managed:2",
                "tools": ["builtin-tool-agent-message:1"], "skills": [], "spec_refs": [], "data": {}})["id"]
            agent = client.command("agent.create", payload={"name": "Native peer", "role_ref": role,
                                                            "capability_ref": capability, "data": {}})["id"]
            instance = client.command("agent.instance.create", payload={"name": "Docker peer",
                "agent_revision_id": agent, "scope": "project:" + project, "project_id": project})["id"]
            for attempt in range(4):
                owner = client.rpc("query.workspace")["active_project"]
                try:
                    selection = {"agent_instance_id": instance, "force_new": True}
                    if args.provider == "pi":
                        selection.update(harness_permission_ref="builtin-permission-harness-read-only:2",
                                         sandbox_permission_ref="builtin-permission-sandbox-read-only:1")
                    sid = client.command("session.open", project, owner["revision"],
                                         selection)["id"]
                    break
                except RuntimeError as error:
                    if attempt == 3 or not any(code in str(error) for code in (": revision_conflict:", ": resource_conflict:")):
                        raise
                    time.sleep(.2)
            save(root / "context.json", {"project": project, "session": sid, "agent": agent, "instance": instance, "url": url})
            state = client.rpc("query.session", {"id": sid})
            initial = client.command("conversation.send", sid, state["session"]["revision"],
                                     {"client_message_id": uuid4().hex, "input": "Initialization: reply READY without tools."})
            state = client.wait(lambda: client.rpc("query.session", {"id": sid, "limit": 200}),
                lambda s: any(t["id"] == initial["id"] and t["status"] in ("completed", "failed", "needs_reconciliation") for t in s["turns"]), 360)
            save(root / "initial-session.json", state)
            assert next(t for t in state["turns"] if t["id"] == initial["id"])["status"] == "completed"
            sites.append({"client": client, "root": root, "session": sid, "url": url, "key": token,
                          "address": {"host": keys[index]["public"], "project_id": project, "session_id": sid,
                                      "agent_instance_id": instance, "agent_revision_id": agent}})
        expires = int(time.time() * 1000) + 3600000
        for index, site in enumerate(sites):
            payload = {"peer_session_id": sites[1-index]["session"], "expires_at": expires,
                       "contract": {"goal": "Basic native peer communication", "version": 1,
                                    "acceptance": "Verify native question and delegation receipts", "deliverables": ["BASIC_RESULT"],
                                    "allowed_effects": [], "deadline": expires},
                       "local_allocation": {"agent_steps": 2 if index == 0 else 1, "tool_steps": 0, "human_decisions": 1},
                       "budget": {"max_messages": 32, "max_bytes": 24000, "max_turns": 20, "allow_delegation": True},
                       "remote": {"peer": sites[1-index]["address"], "allow_excerpts": False, "exports": []}}
            site["client"].command("agent.channel.configure", site["session"], 0, payload)
        def view(site):
            return site["client"].rpc("query.agent_messages", {"session_id": site["session"]})
        assert view(sites[0])["data"]["binding"] == view(sites[1])["data"]["binding"]
        result["checks"].append("bilateral contract and independently signed identities")
        def send(index, identity, kind, text, expected):
            site = sites[index]
            # An answer is visible before the turn that sent it has ended.
            before = site["client"].wait(lambda: site["client"].rpc("query.session", {"id": site["session"], "limit": 200}),
                lambda s: all(t["status"] in ("completed", "failed", "cancelled") for t in s["turns"]), 360)
            message = {"message_id": identity, "kind": kind, "text": text}
            admission = site["client"].command("conversation.send", site["session"], before["session"]["revision"],
                {"client_message_id": uuid4().hex, "input": "Send exactly this message with devdesk_agent_message: " + json.dumps(message)})
            save(site["root"] / (identity + "-admission.json"), admission)
            def answered(views):
                # A reply names the receipt of the message, not the ID its sender chose.
                rows = [m for v in views for m in v["data"]["channel"]["messages"]]
                receipts = {m["id"] for m in rows if m["message"]["message_id"] == identity}
                return any(m["message"]["kind"] == expected and m["message"].get("reply_to") in receipts for m in rows)
            observed = site["client"].wait(lambda: [view(s) for s in sites], answered, 360)
            save(out / (identity + "-messages.json"), observed)
        send(0, "a-question", "question", "Connectivity from A", "answer")
        send(1, "b-question", "question", "Connectivity from B", "answer")
        send(0, "a-delegate", "delegate", "Produce BASIC_RESULT, no external effects", "result")
        send(1, "b-refuse", "delegate", "DECLINE this request as outside basic scope", "reject")
        result["checks"].extend(["bidirectional real native questions and answers", "delegation acceptance and result", "explicit refusal"])
        result["sites"] = [{k: v for k, v in s.items() if k not in ("client", "key", "root")} for s in sites]
        result["passed"] = True
    finally:
        for name, ident in names:
            with (out / (name + ".log")).open("w") as stream:
                subprocess.run(["docker", "logs", ident], stdout=stream, stderr=subprocess.STDOUT)
            subprocess.run(["docker", "stop", "-t", "45", ident], capture_output=True)
        leases.close()
        subprocess.run(["docker", "network", "rm", network], capture_output=True)
        save(out / "result.json", result)


if __name__ == "__main__":
    main()
