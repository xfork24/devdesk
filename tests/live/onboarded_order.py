#!/usr/bin/env python3
"""Place an order on a service that an onboarding run delivered, and check it without the platform's help.

    onboarded_order.py RUN --service NAME --files A.png [B.png] --input JSON [--silent] [--out FILE]

The operator of the Host submits, answers with an empty correction, and downloads every final file. The rows are
compared with the values the samples were drawn from, and the workbook is read back with openpyxl.
"""
import argparse
import hashlib
import io
import json
import random
import sys
import time
import urllib.parse
import uuid
from pathlib import Path

import openpyxl

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tests/e2e/onboarding"))
import scenario  # noqa: E402
from host import Client  # noqa: E402

DONE = ("completed", "failed", "cancelled", "blocked")


def digest(data):
    return hashlib.sha256(data).hexdigest()


class Order:
    def __init__(self, run, service):
        self.client = Client(run)
        self.package, name = service.rsplit(".", 1)
        projects = run.data / self.package / "projects"
        self.project = next(path.name for path in projects.iterdir() if path.is_dir())
        self.epoch = self.client.call("query.domain.active", domain_id=self.package)["epoch"]
        self.scope = {"service": f"{self.package}.{name}", "version": 1}
        self.scope["version"] = max(item["version"] for item in self.call("service.list", scoped=False)["items"] if item["id"] == service)

    def call(self, method, scoped=True, **params):
        return self.client.call(method, project_id=self.project, domain_epoch=self.epoch, **(self.scope if scoped else {}), **params)

    def upload(self, name, data):
        begun = self.call("material.begin", scoped=False, command_id=str(uuid.uuid4()), purpose="reference", name=name, size=len(data), sha256=digest(data))
        offset = begun["offset"]
        while offset < len(data):
            part = data[offset:offset + begun["chunk_size"]]
            query = urllib.parse.urlencode({"project_id": self.project, "upload_id": begun["upload_id"], "offset": offset, "sha256": digest(part), "domain_epoch": self.epoch})
            offset = self.client._send(f"/materials/chunk?{query}", part)["offset"]
        return self.call("material.commit", scoped=False, upload_id=begun["upload_id"])

    def submit(self, values, files, mode, key=None):
        return self.call("service.submit", request_key=key or f"order-{uuid.uuid4().hex[:12]}", input=values, files=files, interaction_mode=mode)

    def finish(self, request, limit=1800):
        answered, end = [], time.time() + limit
        while time.time() < end:
            row = self.call("service.get", request_id=request)
            if row["status"] in DONE:
                return row, answered
            task = row.get("interaction")
            if row["status"] == "waiting_interaction" and task["interaction_id"] not in answered:
                self.call("service.respond", request_id=request, command_id=str(uuid.uuid4()), interaction_id=task["interaction_id"], revision=task["revision"],
                          action=task["actions"][0], answer={"values": {}}, sha256=(task.get("data") or {}).get("sha256"))
                answered.append(task["interaction_id"])
            time.sleep(1)
        raise SystemExit(f"{request} 在 {limit} 秒内没有结束")

    def download(self, request, file):
        query = urllib.parse.urlencode({"project_id": self.project, "domain_epoch": self.epoch, **self.scope, "request_id": request, "file_id": file["file_id"], "revision": file["revision"]})
        with self.client.http.open(f"{self.client.base}/service/file?{query}", timeout=120) as reply:
            data = reply.read()
        assert digest(data) == file["sha256"] and len(data) == file["size"], f"{file['name']} 与回执的摘要不一致"
        return data


def compare(run, names, rows):
    """The rows against the values the samples were drawn from, without spaces, in the order of the upload."""
    drawn = scenario.samples_module(run.case).sheets(random.Random(run.seed))
    wrong, fields = [], 0
    for number, name in enumerate(names):
        read = rows[number]["values"] if number < len(rows) else {}
        for field, value in drawn[name]["values"].items():
            fields += 1
            if read.get(field) != value.replace(" ", ""):
                wrong.append({"file": name, "field": field, "drawn": value.replace(" ", ""), "read": read.get(field)})
    return {"fields": fields, "accuracy": 1 - len(wrong) / fields, "wrong": wrong}


def workbook(data):
    sheets = openpyxl.load_workbook(io.BytesIO(data))
    return {sheet.title: [["" if cell is None else str(cell) for cell in row] for row in sheet.iter_rows(values_only=True)] for sheet in sheets}


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("run")
    parser.add_argument("--service", required=True)
    parser.add_argument("--files", nargs="+", required=True)
    parser.add_argument("--input", required=True, type=json.loads)
    parser.add_argument("--silent", action="store_true")
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    run = scenario.load(args.run)
    order = Order(run, args.service)
    files = [order.upload(name, (run.home / "inputs" / name).read_bytes()) for name in args.files]
    key = f"order-{uuid.uuid4().hex[:12]}"
    mode = "none" if args.silent else "interactive"
    receipt = order.submit(args.input, files, mode, key)
    assert order.submit(args.input, files, mode, key)["request_id"] == receipt["request_id"], "同一请求键办了两次"
    row, answered = order.finish(receipt["request_id"])
    report = {"service": args.service, "request_id": receipt["request_id"], "status": row["status"], "answers": len(answered), "error": row.get("error"), "result": row.get("result"), "files": []}
    if isinstance((row.get("result") or {}).get("rows"), list):
        report["check"] = compare(run, args.files, row["result"]["rows"])
    for file in row.get("files") or []:
        if file["kind"] == "final":
            data = order.download(receipt["request_id"], file)
            report["files"].append({"name": file["name"], "bytes": len(data), "sheets": workbook(data) if file["name"].endswith(".xlsx") else None})
    # The pilot finds the service in the catalog again; the hand-over of a release asks for it.
    report["listed"] = [item["id"] for item in order.call("service.list", scoped=False)["items"]]
    print(json.dumps(report, ensure_ascii=False, indent=1))
    if args.out:
        args.out.write_text(json.dumps(report, ensure_ascii=False, indent=1))


if __name__ == "__main__":
    main()
