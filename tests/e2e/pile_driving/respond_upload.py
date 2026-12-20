"""Upload a file to the lifecycle service the way the service page does."""
import hashlib, json, os, urllib.request, uuid


def upload(c, project, path):
    """Attach a file to the answer the way the service page does (service.upload.*)."""
    data = open(path, "rb").read()
    svc = {"service": "domain-onboarding.lifecycle", "version": 1}
    begin = c.call("service.upload.begin", {**svc, "project_id": project, "command_id": str(uuid.uuid4()),
        "purpose": "input", "name": os.path.basename(path), "size": len(data), "sha256": hashlib.sha256(data).hexdigest()})
    upload_id, offset, chunk = begin["upload_id"], begin["offset"], begin["chunk_size"]
    while offset < len(data):
        part = data[offset:offset + chunk]
        q = f"project_id={project}&upload_id={upload_id}&offset={offset}&sha256={hashlib.sha256(part).hexdigest()}&service={svc['service']}&version=1"
        req = urllib.request.Request(f"{c.base}/service/chunk?{q}", data=part, method="POST", headers={"Origin": c.base})
        with c.opener.open(req, timeout=120) as r:
            offset = json.loads(r.read())["offset"]
    return c.call("service.upload.commit", {**svc, "project_id": project, "upload_id": upload_id})["file_id"]
