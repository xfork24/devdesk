"""Verify every pinned object copy and referenced package before signing storage readiness.
Use PG service configuration for the isolated recovery database connection.
"""

import argparse
import hashlib
import json
import re
import runpy
import subprocess
import time
from pathlib import Path
from urllib.parse import urlsplit

private = runpy.run_path(str(Path(__file__).with_name("catalog.py")))["private"]


def inventory(scope, psql):
    if not re.fullmatch("[0-9a-f]{64}", scope):
        raise ValueError("invalid scope")
    sql = f"""SELECT jsonb_build_object('generation',a.generation,'cursor',a.cursor,
        'objects',(SELECT coalesce(jsonb_object_agg(key,body),'{{}}') FROM runtime_record
                   WHERE scope=a.scope AND kind='object' AND body->>'state'='pinned'),
        'required',(SELECT coalesce(jsonb_agg(DISTINCT digest ORDER BY digest),'[]') FROM (
             SELECT body->>'sha256' digest FROM runtime_record
               WHERE scope=a.scope AND kind='archive' AND body?'sha256' AND NOT body?'segments'
             UNION ALL SELECT part->>'sha256' FROM runtime_record r,
               LATERAL jsonb_array_elements(r.body->'segments') part
               WHERE r.scope=a.scope AND r.kind='archive'
             UNION ALL SELECT body#>>'{{reference,sha256}}' FROM runtime_record
               WHERE scope=a.scope AND kind='upload'
             UNION ALL SELECT f#>>'{{reference,sha256}}' FROM runtime_record r,
               LATERAL jsonb_array_elements(CASE WHEN r.kind='request' THEN r.body->'files' END) f
               WHERE r.scope=a.scope AND r.kind='request'
             UNION ALL SELECT part->>'sha256' FROM runtime_record r,
               LATERAL jsonb_array_elements(CASE WHEN r.kind='upload_session' THEN r.body->'parts' END) part
               WHERE r.scope=a.scope AND r.kind='upload_session'
             UNION ALL SELECT jsonb_array_elements_text(body#>'{{compacted,objects}}') FROM runtime_record
               WHERE scope=a.scope AND kind='archive'
             UNION ALL SELECT part->>'sha256' FROM runtime_record r,
               LATERAL jsonb_array_elements(coalesce(r.body#>'{{compacted,records,segments}}',
                 jsonb_build_array(r.body#>'{{compacted,records}}'))) part
               WHERE r.scope=a.scope AND r.kind='archive' AND r.body?'compacted'
          ) refs),
        'packages',(SELECT coalesce(jsonb_agg(DISTINCT body->>'digest' ORDER BY body->>'digest'),'[]') FROM runtime_record
                   WHERE scope=a.scope AND kind='request' AND body->>'digest' IS NOT NULL))
        FROM runtime_authority a WHERE NOT enabled AND scope='{scope}'"""
    return json.loads(
        subprocess.check_output(
            [*psql, "-XAtq", "-v", "ON_ERROR_STOP=1", "-c", sql], timeout=30
        )
    )


def credentials(store, options):
    """The key of a store as the services find it, see docs/runtime/deployment.md."""
    if options.get("credentials_file"):
        raw = Path(options["credentials_file"]).read_bytes()
    elif options.get("credentials_command"):
        raw = subprocess.check_output(options["credentials_command"], timeout=30)
    else:
        return store["access"], store["secret"], options.get("session_token")
    found = json.loads(raw)
    return found["AccessKeyId"], found["SecretAccessKey"], found.get("SessionToken")


def download(store, scope, address):
    url = store["bucket"].rstrip("/")
    parsed = urlsplit(url)
    if (
        parsed.username
        or not parsed.hostname
        or parsed.query
        or parsed.fragment
        or not (
            parsed.scheme == "https"
            or parsed.scheme == "http"
            and parsed.hostname == "127.0.0.1"
        )
    ):
        raise ValueError("protected object endpoint required")
    options = store.get("object_store") or {}
    access, secret, token = credentials(store, options)
    if not all(
        re.fullmatch(r"[A-Za-z0-9+=/._-]+", text) for text in (access, secret, token or "-")
    ):
        raise ValueError("invalid credentials")
    auth = f'user = "{access}:{secret}"\n'
    if token:
        auth += f'header = "x-amz-security-token: {token}"\n'
    region = options.get("region", "us-east-1")
    if not re.fullmatch("[A-Za-z0-9-]+", region):
        raise ValueError("invalid region")
    authority = options.get("authority")
    trusted = ["--cacert", authority] if authority else []
    return subprocess.check_output(
        [
            "curl",
            "-q",
            "-fs",
            "--max-time",
            "30",
            "--max-filesize",
            "67108864",
            "--config",
            "-",
            "--globoff",
            "--aws-sigv4",
            f"aws:amz:{region}:s3",
            *trusted,
            url + "/" + scope + "/" + address,
        ],
        input=auth.encode(),
        timeout=35,
    )


def verify(config, scope, index):
    if (
        index["generation"] != config["generation"]
        or config["protected_until_ms"] <= time.time() * 1000
    ):
        raise ValueError("generation or retention")
    stores = [config]
    if config.get("mirror"):
        stores.append(config["mirror"])
    if len(stores) != config["required_copies"] or len(
        {s["bucket"].rstrip("/") for s in stores}
    ) != len(stores):
        raise ValueError("wrong copy count")
    # Missing object rows must not silently shrink the inventory. Only an
    # explicitly authorized legacy digest may be read at its digest address.
    objects = dict(index["objects"])
    for digest in index["required"]:
        if not isinstance(digest, str) or not re.fullmatch("[0-9a-f]{64}", digest):
            raise ValueError("invalid reference")
        if digest not in objects:
            if digest not in config.get("legacy_objects", []):
                raise ValueError("missing object generation")
            objects[digest] = {"state": "legacy", "digest": digest, "physical": digest}
    for digest, obj in objects.items():
        if obj["digest"] != digest or not re.fullmatch("[0-9a-f]{64}", obj["physical"]):
            raise ValueError("invalid generation")
        for store in stores:
            data = download(store, scope, obj["physical"])
            if hashlib.sha256(data).hexdigest() != digest or (
                "size" in obj and len(data) != obj["size"]
            ):
                raise ValueError("object mismatch")
    packages = set(index["packages"]) | {config["digest"]}
    for digest in packages:
        path = config["packages"].get(digest)
        if not path or hashlib.sha256(Path(path).read_bytes()).hexdigest() != digest:
            raise ValueError("missing package or digest mismatch")
    evidence = [
        scope,
        index,
        sorted(set(objects) - set(index["objects"])),
        len(stores),
        sorted(packages),
        config["protected_until_ms"],
    ]
    return hashlib.sha256(
        json.dumps(evidence, sort_keys=True, separators=(",", ":")).encode()
    ).hexdigest()


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("scope")
    p.add_argument("profile", type=Path)
    args = p.parse_args()
    print(verify(private(args.profile), args.scope, inventory(args.scope, ["psql"])))
