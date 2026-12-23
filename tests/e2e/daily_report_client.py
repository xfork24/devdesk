#!/usr/bin/env python3
"""Call the published daily-report service (equipment-inspection.daily-report v1) over REST.

Only the standard library is needed. The caller holds a service token (ds_...):

    DEVDESK_SERVICE_TOKEN=ds_... python3 daily_report_client.py --date 2026-12-25 sheet1.png sheet2.png

On the machine that runs the Host, --local-operator issues a 15 minute token with the
operator key and revokes it at the end. --interactive asks before low-confidence values
are accepted; without it they are only marked for review and the result is a draft.
"""
import argparse
import hashlib
import json
import os
import time
import urllib.error
import urllib.request
import uuid
from http.cookiejar import CookieJar
from pathlib import Path
from urllib.parse import urlencode, urlsplit

SERVICE = "equipment-inspection.daily-report"
VERSION = 1
FINISHED = {"completed", "failed", "cancelled"}


def send(opener, url, *, data=None, headers=None, timeout=60):
    try:
        with opener.open(urllib.request.Request(url, data=data, headers=headers or {}), timeout=timeout) as reply:
            return reply.read()
    except urllib.error.HTTPError as error:
        raise SystemExit(f"HTTP {error.code} {urlsplit(url).path}: {error.read().decode(errors='replace')}") from None


class Service:
    def __init__(self, base, project, token):
        self.base, self.token = base.rstrip("/"), token
        self.scope = f"/v1/projects/{project}/services/{SERVICE}/versions/{VERSION}"
        self.opener = urllib.request.build_opener()

    def call(self, path, body=None, *, raw=None, key=None):
        headers = {"Authorization": f"Bearer {self.token}"}
        if key:
            headers["Idempotency-Key"] = key
        if raw is not None:
            headers["Content-Type"] = "application/octet-stream"
        elif body is not None:
            headers["Content-Type"] = "application/json"
            raw = json.dumps(body).encode()
        return send(self.opener, self.base + path, data=raw, headers=headers)

    def json(self, *args, **kwargs):
        return json.loads(self.call(*args, **kwargs))

    def upload(self, path):
        content = path.read_bytes()
        session = self.json(self.scope + "/uploads", key=str(uuid.uuid4()), body={
            "name": path.name, "size": len(content), "purpose": "input",
            "sha256": hashlib.sha256(content).hexdigest()})
        offset, upload = session["offset"], f"{self.scope}/uploads/{session['upload_id']}"
        while offset < len(content):
            part = content[offset:offset + session["chunk_size"]]
            query = urlencode({"offset": offset, "sha256": hashlib.sha256(part).hexdigest()})
            offset = self.json(f"{upload}/chunks?{query}", raw=part)["offset"]
        return self.json(upload + "/commit", body={})["file_id"]

    def submit(self, date, files, mode, key):
        return self.json(self.scope + "/requests", key=key, body={
            "input": {"inspection_date": date}, "files": files, "interaction_mode": mode})["request_id"]

    def confirm(self, request_id, task):
        """Show the question and send the corrections; an empty answer accepts every value."""
        print(json.dumps(task["data"], ensure_ascii=False, indent=1)[:3000])
        text = input('更正，格式 {"0:run_hours": "1320h"}，直接回车表示全部认可：').strip()
        body = {"revision": task["revision"], "action": "confirm",
                "answer": {"values": json.loads(text) if text else {}}}
        if task["data"].get("sha256"):
            body["sha256"] = task["data"]["sha256"]
        self.call(f"/v1/requests/{request_id}/interactions/{task['interaction_id']}/respond",
                  body, key=str(uuid.uuid4()))

    def wait(self, request_id, timeout):
        answered, deadline = set(), time.monotonic() + timeout
        while time.monotonic() < deadline:
            request = self.json(f"/v1/requests/{request_id}")
            if request["status"] in FINISHED:
                return request
            task = request.get("interaction")
            if task and task["interaction_id"] not in answered:
                self.confirm(request_id, task)
                answered.add(task["interaction_id"])
            time.sleep(1)
        raise SystemExit(f"等待超时，请求仍在处理，可稍后按编号查询：{request_id}")

    def download(self, request_id, out):
        out.mkdir(parents=True, exist_ok=True)
        for item in self.json(f"/v1/requests/{request_id}/files")["items"]:
            if item["kind"] == "input":
                continue
            content = self.call(f"/v1/requests/{request_id}/files/{item['file_id']}?revision={item['revision']}")
            if hashlib.sha256(content).hexdigest() != item["sha256"]:
                raise SystemExit(f"下载内容与登记摘要不一致：{item['name']}")
            target = out / Path(item["name"]).name
            target.write_bytes(content)
            print("已下载", target)


class Operator:
    """The local operator session; only it may issue or revoke service tokens."""

    def __init__(self, base, project):
        self.base = base.rstrip("/")
        self.scope = {"project_id": project, "service": SERVICE, "version": VERSION}
        self.opener = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(CookieJar()))
        key = Path.home() / ".devdesk-host-auth" / f"{urlsplit(self.base).port}.token"
        self.post("/session", {"access_token": key.read_text().strip()})

    def post(self, path, body):
        return send(self.opener, self.base + path, data=json.dumps(body).encode(),
                    headers={"Content-Type": "application/json"})

    def rpc(self, method, **params):
        reply = json.loads(self.post("/rpc", {"jsonrpc": "2.0", "id": 1, "method": method,
                                              "params": {**self.scope, **params}}))
        if "error" in reply:
            raise SystemExit(f"{method}: {reply['error']['message']}")
        return reply["result"]


def run(service, args):
    files = [service.upload(path) for path in args.images]
    request_id = service.submit(args.date, files, "interactive" if args.interactive else "none",
                                args.key or str(uuid.uuid4()))
    print("请求编号", request_id)
    request = service.wait(request_id, args.timeout)
    if request["status"] != "completed":
        raise SystemExit(f"未完成（{request['status']}）：{json.dumps(request.get('error'), ensure_ascii=False)}")
    result = request["result"]
    print(f"第 {result['sequence']} 份，状态 {result['status']}")
    for row in result["rows"]:
        print(args.images[row["file"]].name, json.dumps(row["values"], ensure_ascii=False))
    service.download(request_id, args.out)


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("images", nargs="+", type=Path, help="1 到 200 张 PNG 点检表")
    p.add_argument("--date", required=True, help="点检日期 YYYY-MM-DD")
    p.add_argument("--interactive", action="store_true", help="低置信度的值由人确认，结果为 formal")
    p.add_argument("--key", help="幂等键；网络中断后用同一个键和同样的内容重发，不会重复办理")
    p.add_argument("--base", default="http://127.0.0.1:4392")
    p.add_argument("--project", default="730cb187-9900-4a2e-8720-d9b404f25b59")
    p.add_argument("--out", type=Path, default=Path("daily-report-out"))
    p.add_argument("--timeout", type=float, default=600)
    p.add_argument("--local-operator", action="store_true", help="在 Host 本机临时签发令牌，用完撤销")
    args = p.parse_args()
    if not args.local_operator:
        token = os.environ.get("DEVDESK_SERVICE_TOKEN") or p.error("请设置 DEVDESK_SERVICE_TOKEN，或在本机加 --local-operator")
        return run(Service(args.base, args.project, token), args)
    operator = Operator(args.base, args.project)
    grant = operator.rpc("service.grant", source="python-client", subject="local-caller",
                         role="requester", ttl_seconds=900)
    try:
        run(Service(args.base, args.project, grant["token"]), args)
    finally:
        operator.rpc("service.revoke", grant_id=grant["grant_id"])


if __name__ == "__main__":
    main()
