import type { Row } from "../../sdk/rpc-types";

export type CallShape = {
  origin: string;
  projectId: string;
  service: string;
  version: number;
  input: unknown;
  mode: string;
  modes: string[];
  minFiles: number;
  maxFiles: number;
};

/** JSON strings are also Python strings; only the three constants differ. */
export function python(value: unknown, indent = 0): string {
  if (value === null || value === undefined) return "None";
  if (typeof value === "boolean") return value ? "True" : "False";
  if (typeof value !== "object") return JSON.stringify(value);
  const inner = " ".repeat(indent + 4);
  const close = " ".repeat(indent);
  const rows = Array.isArray(value)
    ? value.map((item) => python(item, indent + 4))
    : Object.entries(value).map(
        ([key, item]) => `${JSON.stringify(key)}: ${python(item, indent + 4)}`,
      );
  const [open, end] = Array.isArray(value) ? ["[", "]"] : ["{", "}"];
  return rows.length
    ? `${open}\n${rows.map((row) => inner + row).join(",\n")},\n${close}${end}`
    : open + end;
}

const shell = (text: string) => `'${text.replaceAll("'", `'\\''`)}'`;

export const servicePath = (
  call: Pick<CallShape, "projectId" | "service" | "version">,
) =>
  `/v1/projects/${call.projectId}/services/${call.service}/versions/${call.version}`;

/** A standalone script: upload, submit, answer, wait, download into `--out`. */
export function pythonExample(call: CallShape): string {
  const takesFiles = call.maxFiles > 0;
  const both = call.modes.length > 1;
  const mode = both
    ? `"interactive" if args.interactive else "none"`
    : JSON.stringify(call.modes[0]);
  return `#!/usr/bin/env python3
"""调用领域服务 ${call.service} v${call.version}。只需要 Python 标准库。

    DEVDESK_SERVICE_TOKEN=ds_... python3 call_service.py${takesFiles ? " 文件..." : ""} --out result
"""
import argparse
import hashlib
import json
import os
import time
import urllib.error
import urllib.request
import uuid
from pathlib import Path
from urllib.parse import urlencode

SCOPE = ${JSON.stringify(servicePath(call))}
INPUT = ${python(call.input)}


def call(path, body=None, raw=None, key=None):
    headers = {"Authorization": "Bearer " + os.environ["DEVDESK_SERVICE_TOKEN"]}
    if key:
        headers["Idempotency-Key"] = key
    if raw is not None:
        headers["Content-Type"] = "application/octet-stream"
    elif body is not None:
        headers["Content-Type"] = "application/json"
        raw = json.dumps(body).encode()
    try:
        with urllib.request.urlopen(urllib.request.Request(args.base + path, data=raw, headers=headers)) as reply:
            return reply.read()
    except urllib.error.HTTPError as error:
        raise SystemExit(f"HTTP {error.code} {path}: {error.read().decode(errors='replace')}") from None


def upload(path):
    content = path.read_bytes()
    session = json.loads(call(SCOPE + "/uploads", {
        "name": path.name, "size": len(content), "sha256": hashlib.sha256(content).hexdigest(),
    }, key=str(uuid.uuid4())))
    target, offset = f"{SCOPE}/uploads/{session['upload_id']}", session["offset"]
    while offset < len(content):
        part = content[offset:offset + session["chunk_size"]]
        query = urlencode({"offset": offset, "sha256": hashlib.sha256(part).hexdigest()})
        offset = json.loads(call(f"{target}/chunks?{query}", raw=part))["offset"]
    return json.loads(call(target + "/commit", {}))["file_id"]


def answer(request_id, task):
    print(json.dumps(task["data"], ensure_ascii=False, indent=1))
    action = input(f"动作（{'、'.join(task['actions'])}）：").strip()
    text = input("答复，JSON，直接回车表示空：").strip()
    body = {"revision": task["revision"], "action": action, "answer": json.loads(text) if text else {}}
    if task["data"].get("sha256"):
        body["sha256"] = task["data"]["sha256"]
    call(f"/v1/requests/{request_id}/interactions/{task['interaction_id']}/respond", body, key=str(uuid.uuid4()))


parser = argparse.ArgumentParser()
${takesFiles ? `parser.add_argument("files", nargs="${call.minFiles ? "+" : "*"}", type=Path, help="${call.minFiles} 到 ${call.maxFiles} 个文件")\n` : ""}${both ? `parser.add_argument("--interactive", action="store_true", help="允许服务中途提问")\n` : ""}parser.add_argument("--out", type=Path, default=Path("result"), help="交付文件的输出目录")
parser.add_argument("--key", default=str(uuid.uuid4()), help="幂等键；重试时用同一个键，不会重复办理")
parser.add_argument("--timeout", type=float, default=3600, help="最多等待的秒数")
parser.add_argument("--base", default=${JSON.stringify(call.origin)})
args = parser.parse_args()

request_id = json.loads(call(SCOPE + "/requests", {
    "input": INPUT,
    "files": [${takesFiles ? "upload(path) for path in args.files" : ""}],
    "interaction_mode": ${mode},
}, key=args.key))["request_id"]
print("请求编号", request_id)

answered, deadline = set(), time.monotonic() + args.timeout
while True:
    request = json.loads(call(f"/v1/requests/{request_id}"))
    if request["status"] in ("completed", "failed", "cancelled"):
        break
    task = request.get("interaction")
    if task and task["interaction_id"] not in answered:
        answer(request_id, task)
        answered.add(task["interaction_id"])
    if time.monotonic() > deadline:
        raise SystemExit("等待超时，请求仍在处理")
    time.sleep(1)
if request["status"] != "completed":
    raise SystemExit(f"{request['status']}: {json.dumps(request.get('error'), ensure_ascii=False)}")
print(json.dumps(request["result"], ensure_ascii=False, indent=2))

args.out.mkdir(parents=True, exist_ok=True)
for item in json.loads(call(f"/v1/requests/{request_id}/files"))["items"]:
    if item["kind"] == "input":
        continue
    content = call(f"/v1/requests/{request_id}/files/{item['file_id']}?revision={item['revision']}")
    if hashlib.sha256(content).hexdigest() != item["sha256"]:
        raise SystemExit("下载内容与登记摘要不一致：" + item["name"])
    target = args.out / Path(item["name"]).name
    target.write_bytes(content)
    print("已下载", target)
`;
}

export function curlExample(call: CallShape): string {
  const auth = `-H "Authorization: Bearer $DEVDESK_SERVICE_TOKEN"`;
  const base = call.origin + servicePath(call);
  const json = `-H 'Content-Type: application/json'`;
  const lines = [];
  if (call.maxFiles > 0)
    lines.push(
      "# 每个文件先上传：开始、按 chunk_size 分块、提交，得到 file_id",
      `curl -sS ${auth} ${json} ${shell(base + "/uploads")} \\`,
      `  -d "{\\"name\\":\\"$(basename "$FILE")\\",\\"size\\":$(wc -c < "$FILE" | tr -d ' '),\\"sha256\\":\\"$(shasum -a 256 "$FILE" | cut -d' ' -f1)\\"}"`,
      `curl -sS ${auth} -H 'Content-Type: application/octet-stream' --data-binary "@$FILE" \\`,
      `  ${shell(base)}"/uploads/$UPLOAD_ID/chunks?offset=0&sha256=$(shasum -a 256 "$FILE" | cut -d' ' -f1)"`,
      `curl -sS ${auth} ${json} -d '{}' ${shell(base)}"/uploads/$UPLOAD_ID/commit"`,
      "",
    );
  const body = {
    input: call.input,
    files: call.maxFiles > 0 ? ["<file_id>"] : [],
    interaction_mode: call.mode,
  };
  lines.push(
    "# 提交。重试时保持同一个幂等键",
    `curl -sS ${auth} ${json} -H "Idempotency-Key: $(uuidgen)" ${shell(base + "/requests")} \\`,
    `  -d ${shell(JSON.stringify(body, null, 2))}`,
    "",
    "# 查询状态和结果",
    `curl -sS ${auth} ${shell(call.origin)}"/v1/requests/$REQUEST_ID"`,
    "",
    "# 列出并下载交付文件",
    `curl -sS ${auth} ${shell(call.origin)}"/v1/requests/$REQUEST_ID/files"`,
    `curl -sS ${auth} -o result.bin ${shell(call.origin)}"/v1/requests/$REQUEST_ID/files/$FILE_ID?revision=1"`,
  );
  return lines.join("\n") + "\n";
}

export function rpcExample(call: CallShape): string {
  const body: Row = {
    jsonrpc: "2.0",
    id: 1,
    method: "service.submit",
    params: {
      project_id: call.projectId,
      service: call.service,
      version: call.version,
      request_key: "<幂等键>",
      input: call.input,
      files: call.maxFiles > 0 ? ["<file_id>"] : [],
      interaction_mode: call.mode,
    },
  };
  return JSON.stringify(body, null, 2) + "\n";
}
