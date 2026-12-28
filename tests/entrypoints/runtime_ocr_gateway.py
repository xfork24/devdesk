"""Opt-in signed recognition with a synthetic TLS endpoint and frozen policy."""

import base64
import hashlib
import json
import os
import ssl
import subprocess
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

from domain_runtime import ROOT, until
from runtime_inspection import DATE, sample, uid
from runtime_pool import stop


class Gateway(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        obj = json.loads(self.rfile.read(int(self.headers["content-length"])))
        assert self.path == "/recognize"
        assert self.headers["Authorization"] == "Bearer temporary-test-key"
        assert set(obj) == {"mime_type", "image_base64", "model", "revision"}
        assert base64.b64decode(obj["image_base64"]).startswith(b"\x89PNG")
        self.server.calls.append(self.headers["Idempotency-Key"])
        if self.server.drop:
            self.close_connection = True
            return
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.end_headers()
        self.wfile.write(
            json.dumps(
                {
                    "text": "15",
                    "confidence": 0.4,
                    "model": obj["model"],
                    "revision": obj["revision"],
                }
            ).encode()
        )


def gateway(pool, *, neutral=False):
    cert = pool.root / "ca.pem"
    key = pool.root / "key.pem"
    conf = pool.root / "ca.cnf"
    conf.write_text(
        "[req]\ndistinguished_name=dn\nx509_extensions=ext\nprompt=no\n[dn]\nCN=localhost\n[ext]\nsubjectAltName=DNS:localhost\nbasicConstraints=critical,CA:TRUE\n"
    )
    subprocess.run(
        [
            "openssl",
            "req",
            "-x509",
            "-newkey",
            "rsa:2048",
            "-sha256",
            "-nodes",
            "-days",
            "1",
            "-keyout",
            key,
            "-out",
            cert,
            "-config",
            conf,
        ],
        check=True,
        stderr=subprocess.DEVNULL,
    )
    previous = {key: os.environ[key] for key in ("DEVDESK_OCR_KEY_TEST", "DEVDESK_OCR_CA_FILE") if key in os.environ}
    pool.callback(os.environ.update, previous)
    pool.callback(os.environ.pop, "DEVDESK_OCR_CA_FILE", None)
    pool.callback(os.environ.pop, "DEVDESK_OCR_KEY_TEST", None)
    os.environ.pop("DEVDESK_OCR_KEY_TEST", None)
    os.environ["DEVDESK_OCR_CA_FILE"] = str(cert)
    service = ThreadingHTTPServer(("127.0.0.1", 0), Gateway)
    service.calls = []
    service.drop = False
    tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    tls.load_cert_chain(cert, key)
    service.socket = tls.wrap_socket(service.socket, server_side=True)
    pool.callback(service.server_close)
    pool.callback(service.shutdown)
    threading.Thread(target=service.serve_forever, daemon=True).start()
    req = {
        "contract": "ocr/1",
        "regions": ["approved"],
        "allow_external": True,
        "capabilities": ["image-input"],
        "lock": {"revision": "v2"},
    }
    package = pool.root / "opt-in.zip"
    script = """
    import {zip,unzip} from './sdk/domain/lib/zip.mjs';
    import {generateKeyPair,signZip} from './sdk/domain/lib/sign.mjs';
    import fs from 'node:fs';
    const entries=unzip(fs.readFileSync(process.argv[1]));
    const m=JSON.parse(entries['manifest.json']);
    m.services[0].recognition=JSON.parse(process.argv[3]);
    entries['manifest.json']=Buffer.from(JSON.stringify(m));
    const keys=generateKeyPair();
    process.stdout.write(keys.publicKeyBase64);
    fs.writeFileSync(process.argv[2],signZip(zip(entries),{privateKeyPem:keys.privateKeyPem,keyId:'fixture',publisher:'isolated'}).archive);
    """
    content_key = subprocess.check_output(
        [
            "node",
            "--input-type=module",
            "-e",
            script,
            pool.cfg["packages"][pool.cfg["digest"]],
            package,
            json.dumps(req),
        ],
        cwd=ROOT,
        text=True,
    )
    digest = hashlib.sha256(package.read_bytes()).hexdigest()
    row = {
        "contract": "ocr/1",
        "region": "approved",
        "capabilities": ["image-input"],
        "provider": "synthetic",
        "kind": "ocr_model",
        "deployment": "external",
        "model": "fixture",
        "revision": "v2",
        "cost_micros": 2,
        "available": 1,
        "healthy": True,
        "latency_ms": 100,
    }
    policy = {
        "enabled": True,
        "concurrency": 1,
        "budget_micros": 32,
        "selection": req,
        "candidates": [{**row, "revision": "v1"}, row],
    }
    signer = pool.root / "receipt.pem"
    public = subprocess.check_output(
        [
            "node",
            "-e",
            """
        const {privateKey,publicKey}=require('node:crypto').generateKeyPairSync('ed25519');
        require('node:fs').writeFileSync(process.argv[1],privateKey.export({format:'pem',type:'pkcs8'}),{mode:0o600});
        process.stdout.write(publicKey.export({format:'der',type:'spki'}).subarray(-32).toString('base64'));
    """,
            signer,
        ],
        text=True,
    )
    grant = {
        "receipt_public_key": public,
        **row,
        "package_digest": digest,
        "endpoint": f"https://localhost:{service.server_port}/recognize",
        "allow_full_image": True,
        "allow_external": True,
        "credential_env": "DEVDESK_OCR_KEY_TEST",
    }
    # This opt-in variant was re-signed above. Trust only its ephemeral fixture
    # key, without inheriting the original report's signing identity.
    pool.cfg["trusted_keys"] = [
        {"publisher": "isolated", "key_id": "fixture", "added_at": 1, "public_key": content_key}
    ]
    pool.cfg.update(digest=digest, packages={digest: str(package)}, ocr=policy)
    # Control preflights the signed routing policy too. Only the Runtime
    # that submits a call needs the credential value.
    pool.cfg["ocr_connections"] = {"synthetic": grant}
    pool.start("control")
    os.environ["DEVDESK_OCR_KEY_TEST"] = "temporary-test-key"
    node = pool.start("runtime")
    if neutral:
        from runtime_parity import picture
        image = pool.root / "reading.png"
        image.write_bytes(picture())
    else:
        image, _, _ = sample(pool.out, seed=2604)
    upload = pool.rpc(
        "upload",
        name=image.name,
        media_type="image/png",
        content_base64=base64.b64encode(image.read_bytes()).decode(),
    )

    def submit():
        return pool.rpc(
            "submit",
            request_key=uid(),
            input={"title": "meter"} if neutral else {"inspection_date": DATE},
            files=[upload["file_id"]],
            interaction_mode="interactive",
        )["request_id"]

    rid = submit()
    pool.wait(rid, "waiting_interaction")
    info = pool.rpc("providers", "admin", request_id=rid, step=0)
    assert (
        info["reserved_micros"] == 16 and len(service.calls) == 8 and all(service.calls)
    ), (info, service.calls)
    assert (
        info["binding"]["state"] == "acknowledged"
        and info["binding"]["candidates"][0]["reason"] == "lock"
    )
    assert "temporary-test-key" not in json.dumps(
        info
    ) and "localhost" not in json.dumps(info)
    service.drop = True
    other = submit()

    def sent():
        return len(service.calls) > 8

    until(sent)
    stop(node)
    pool.start("runtime")
    state = pool.wait(other, "blocked")
    assert state["error"]["code"] == "ocr_needs_reconciliation", state
    after = pool.rpc("providers", "admin", request_id=other, step=0)
    assert (
        after["reserved_micros"] == 32
        and after["binding"]["state"] == "awaiting_receipt"
    )
    from runtime_upgrade import _refused

    pool.rpc("cancel", request_id=other, command_id=uid())
    stopping = pool.wait(other, "cancelling")
    assert stopping["pending"] == "ocr_needs_reconciliation", stopping
    count = len(service.calls)

    def proofs(info):
        batch = info["binding"]["batch_id"]
        rows = []
        for region in range(8):
            key = hashlib.sha256(f"{batch}/0/0/{region}".encode()).hexdigest()
            assert service.calls.count(key) == 1, service.calls
            rows.append(
                {
                    "request_id": key,
                    "model": "fixture",
                    "provider": "synthetic",
                    "revision": "v2",
                    "charged_micros": 1,
                    "status": "charged",
                }
            )
        return json.loads(
            subprocess.check_output(
                [
                    "node",
                    "-e",
                    r"""
            const fs=require("node:fs"),crypto=require("node:crypto");
            const key=fs.readFileSync(process.argv[1]);
            const receipts=JSON.parse(fs.readFileSync(0)).map(row=>{
                const payload=JSON.stringify(row);
                const signature=crypto.sign(null,Buffer.from("devdesk-ocr-receipt-v1\n"+payload),key).toString("base64");
                return {payload,signature};
            });
            console.log(JSON.stringify(receipts))
        """,
                    signer,
                ],
                input=json.dumps(rows),
                text=True,
            )
        )

    first = proofs(info)
    missing = proofs(after)

    def reconcile(rid, proof):
        return pool.rpc(
            "providers.reconcile", "admin", request_id=rid, step=0, proofs=proof
        )

    _refused("incomplete_proof", lambda: reconcile(other, missing[:-1]))
    _refused("invalid_proof", lambda: reconcile(other, first))
    assert pool.rpc("get", request_id=other)["status"] == "cancelling"
    paid = reconcile(rid, first)
    assert paid == reconcile(rid, first) and paid["body_available"]
    lost = reconcile(other, missing)
    assert (
        lost["charged_micros"] == 8
        and lost["released_micros"] == 8
        and not lost["body_available"]
    )
    assert reconcile(other, missing) == lost
    final = pool.wait(other, "cancelled")
    assert not final["result"] and len(service.calls) == count, final
    assert pool.rpc("providers", "admin")["reserved_micros"] == 16
    report = {
        "reconciled": 16,
        "missing_body": lost,
        "statuses": [state["status"], stopping["status"], final["status"]],
        "success": rid,
        "uncertain": other,
        "reserved": 32,
        "requests": len(service.calls),
        "selected": info["binding"]["provider"],
        "reason": state["error"]["code"],
    }
    (pool.out / "gateway.json").write_text(json.dumps(report, indent=2))
    print(report)
    return report
