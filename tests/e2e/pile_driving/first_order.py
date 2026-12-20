"""Pilot first order for a released service, the way the approved pilot does it on a website.

first_order.py <plan.json>   plan = {project_id, service, version, pilot{source, subject}, first}
  Mints the pilot's requester grant (the signed pilot subject) and a reviewer grant (same source),
  uploads the signed first-order originals from inputs/, submits, answers as reviewer with the
  signed responses, reads the result back, downloads every final file and lists the public catalog.
  The operator session only mints the two grants; everything else uses bearer tokens.
"""
import glob
import hashlib
import json
import sys
import time
import urllib.parse
import urllib.request
import uuid

from rpc import Client


def sha256(data):
    return hashlib.sha256(data).hexdigest()


class Bearer:
    def __init__(self, base, token, scope):
        self.base, self.token, self.scope = base, token, scope
        self.opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))

    def raw(self, path, data=None, binary=False):
        headers = {"Authorization": "Bearer " + self.token}
        if data is not None:
            headers["Content-Type"] = "application/octet-stream" if binary else "application/json"
            if not binary:
                data = json.dumps(data).encode()
        req = urllib.request.Request(self.base + path, data=data, headers=headers)
        with self.opener.open(req, timeout=60) as resp:
            return resp.read()

    def call(self, method, **params):
        body = {"jsonrpc": "2.0", "id": uuid.uuid4().hex, "method": "service." + method,
                "params": {**self.scope, **params}}
        reply = json.loads(self.raw("/rpc", body))
        if "error" in reply:
            raise RuntimeError(f"service.{method}: {json.dumps(reply['error'], ensure_ascii=False)[:800]}")
        return reply["result"]

    def upload(self, name, content):
        key = uuid.uuid4().hex
        begin = self.call("upload.begin", command_id=key, purpose="input", name=name,
                          size=len(content), sha256=sha256(content))
        offset = begin["offset"]
        while offset < len(content):
            part = content[offset: offset + begin["chunk_size"]]
            query = urllib.parse.urlencode({**self.scope, "upload_id": begin["upload_id"],
                                            "offset": offset, "sha256": sha256(part)})
            offset = json.loads(self.raw("/service/chunk?" + query, part, binary=True))["offset"]
        return self.call("upload.commit", upload_id=begin["upload_id"], command_id=key)["file_id"]


def main():
    plan = json.load(open(sys.argv[1]))
    c = Client()
    scope = {"project_id": plan["project_id"], "service": plan["service"], "version": plan["version"]}
    pilot, first = plan["pilot"], plan["first"]

    def grant(role, subject):
        return c.call("service.grant", {**scope, "role": role, "subject": subject,
                                        "source": pilot["source"], "ttl_seconds": 3600})["token"]

    requester = Bearer(c.base, grant("requester", pilot["subject"]), scope)
    reviewer = Bearer(c.base, grant("reviewer", "打桩日报复核员（试点）"), scope)
    print("grants minted: requester = signed pilot subject, reviewer = same source")

    originals = {sha256(open(p, "rb").read()): open(p, "rb").read() for p in glob.glob("inputs/*")}
    files = [requester.upload(f["name"], originals[f["sha256"]]) for f in first.get("files", [])]
    print("uploaded", len(files), "original(s)")
    receipt = requester.call("submit", request_key="first-" + uuid.uuid4().hex[:12], input=first["input"],
                             files=files, interaction_mode="interactive")
    rid = receipt["request_id"]
    print("submitted", rid, receipt["status"])
    replies = list(first.get("responses", []))
    deadline = time.time() + 900
    while True:
        row = requester.call("get", request_id=rid)
        if row["status"] in ("completed", "failed", "cancelled", "blocked"):
            break
        if row["status"] == "waiting_interaction" and replies:
            task = row["interaction"]
            reply = replies.pop(0)
            if reply["role"] != task["role"] or reply["action"] not in task["actions"]:
                raise SystemExit(f"signed answer does not fit the interaction: {task}")
            who = reviewer if task["role"] == "reviewer" else requester
            who.call("respond", request_id=rid, command_id=uuid.uuid4().hex,
                     interaction_id=task["interaction_id"], revision=task["revision"],
                     action=reply["action"], answer=reply["answer"],
                     sha256=(task.get("data") or {}).get("sha256"))
            print("answered", task["role"], reply["action"])
        if time.time() > deadline:
            raise SystemExit("first order timed out: " + row["status"])
        time.sleep(1)
    print("first order", row["status"], json.dumps(row.get("error"), ensure_ascii=False) if row.get("error") else "")
    if row["status"] != "completed":
        raise SystemExit(1)
    print("rows", json.dumps(row["result"].get("rows"), ensure_ascii=False))
    for f in row["files"]:
        if f["kind"] != "final":
            continue
        q = urllib.parse.urlencode({**scope, "request_id": rid, "file_id": f["file_id"], "revision": f["revision"]})
        data = requester.raw("/service/file?" + q)
        ok = sha256(data) == f["sha256"] and len(data) == f["size"]
        print("downloaded", f["name"], len(data), "bytes", "sha256 ok" if ok else "SHA256 MISMATCH")
    print("catalog", [s["id"] for s in requester.call("list").get("items", [])])


if __name__ == "__main__":
    main()
