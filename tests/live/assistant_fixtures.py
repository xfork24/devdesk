import base64
import hashlib
import json
import subprocess
import uuid


def uid():
    return str(uuid.uuid4())


from pathlib import Path


def extension(rpc, root, version=1, code=None):
    d = Path(root) / ("plugins-" + str(version))
    d.mkdir()
    tool = "harbor.measure"
    handler = tool + ".convert"
    script = d / "run.py"
    if code is None:
        code = "round(n * 1852)"
    script.write_text(f"""#!/usr/bin/env python3
import json,sys
for line in sys.stdin:
 r=json.loads(line)
 m=r['method']
 if m=='extension.describe':out=dict(id='{tool}',version={version},handlers=['{handler}'],rpc_methods=[])
 elif m=='extension.prepare_tool':out=dict(plan=r['params']['arguments'])
 elif m=='extension.execute_tool':
  n=r['params']['plan']['distance']
  out=dict(status='completed',output=dict(meters={code},version={version},proof=r['params']['execution_id']))
 else:out=None
 print(json.dumps(dict(jsonrpc='2.0',id=r['id'],result=out)),flush=True)
""")
    script.chmod(0o755)
    sha = lambda b: hashlib.sha256(b).hexdigest()
    executable = sha(script.read_bytes())
    schema = {
        "type": "object",
        "description": "海上里程换算，把以海里（nautical miles）表示的航程换算为整米，返回 meters 和证明编号。",
        "properties": {"distance": {"type": "number"}},
        "required": ["distance"],
        "additionalProperties": False,
    }
    doc = {
        "format": 1,
        "id": tool,
        "version": version,
        "privileged": False,
        "executable": script.name,
        "executable_sha256": executable,
        "handlers": [{"name": handler, "read_only": True, "requires_network": False}],
        "tools": [
            {
                "identity": "harbor-measure-distance",
                "revision": version,
                "name": "海里换算",
                "handler": handler,
                "input_schema": schema,
            }
        ],
        "sandbox_profile": "unsandboxed",
    }
    manifest = json.dumps(doc).encode()
    (d / "extension.json").write_bytes(manifest)
    digest = sha(
        b"manifest.json\0"
        + sha(manifest).encode()
        + b"\nexecutable\0"
        + executable.encode()
        + b"\n"
    )
    signed = json.loads(
        subprocess.check_output(
            [
                "node",
                "-e",
                """const c=require('node:crypto');const {publicKey,privateKey}=c.generateKeyPairSync('ed25519');console.log(JSON.stringify({public_key:publicKey.export({type:'spki',format:'der'}).subarray(-32).toString('base64'),signature:c.sign(null,Buffer.from('devdesk-external-extension-v1\\n'+process.argv[1]),privateKey).toString('base64')}))""",
                digest,
            ]
        )
    )
    trust = {
        "key_id": "test-port-" + str(version),
        "publisher": "Pilot",
        "public_key": signed["public_key"],
    }
    (d / "extension.sig.json").write_text(
        json.dumps(
            dict(
                **trust,
                algorithm="ed25519",
                signature=signed["signature"],
                payload_digest=digest,
            )
        )
    )
    rpc("domain.trust.add", **trust)
    review = rpc("extension.external.review", dir=str(d))
    assert review["signature"]["status"] == "trusted"
    rpc(
        "extension.external." + ("register" if version == 1 else "upgrade"),
        dir=str(d),
        approved_review_digest=review["review_digest"],
    )
    print("L1", version, digest)
    return d


def package(rpc, root, *, upgrade=False):
    import sys

    sys.path.insert(0, "tests/fixtures/intake")
    from build import build

    path = Path(root) / ("updated.zip" if upgrade else "service.zip")
    build(path, ui=upgrade, delegated_review=not upgrade)
    archive = base64.b64encode(path.read_bytes()).decode()
    review = rpc("domain.review", archive=archive)
    digest = rpc(
        "domain.install",
        archive=archive,
        approved_review_digest=review["review_digest"],
    )["digest"]
    domain = "intake-register"
    epoch = rpc("query.domain.active", domain_id=domain)["epoch"]
    epoch = rpc("domain.activate", digest=digest, epoch=epoch)["epoch"]
    pid = rpc(
        "domain.project.create",
        domain_id=domain,
        epoch=epoch,
        title="新港收文" if upgrade else "港口收文",
        command_id=uid(),
    )["id"]
    if upgrade:
        print("updated L2", pid, digest)
        return pid
    peer = rpc(
        "domain.project.create",
        domain_id=domain,
        epoch=epoch,
        title="档案复核",
        command_id=uid(),
    )["id"]
    rpc(
        "service.bind",
        project_id=pid,
        service=domain + ".register",
        version=1,
        target_project_id=peer,
        target_service=domain + ".verify",
        target_version=1,
        enabled=True,
        review=True,
    )
    try:
        rpc(
            "service.submit",
            project_id=peer,
            service=domain + ".verify",
            version=1,
            request_key=uid(),
            interaction_mode="interactive",
            input={"title": "direct"},
        )
    except RuntimeError as ex:
        assert "permission_denied" in str(ex)
    else:
        raise AssertionError("internal invocation accepted")
    print("L2", pid, digest)
    return pid
