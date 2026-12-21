"""Submit the 打桩日报 onboarding request the way the workbench does (upload PNG, then service.submit)."""
import hashlib, json, urllib.request, uuid
from rpc import Client

REQUEST = """每天会生成很多打桩记录（png图片格式），里面有手写的打桩信息，你需要提取每个打桩记录的重要信息，形成excel格式的打桩日报。
具体来说，如下字段需要被OCR识别和提取：location of work, pilecap reference, 3个pile ID, installation load, final penetration, temp comp/blow, set/last 10 blows。这些字段名称作为表头，每个打桩记录生成一行。
注意，每张图片的大小可能不一致（有缩放），但这些信息是都有的。对于每一个值的识别，OCR模型需要提供该值的置信度，置信度超过90%自动接纳，否则需要用户二次确认。

1. 对于这张图，location of work 值为N3D2, pilecap reference值为 SB07-19 这两个值在图片顶部。三个pile ID在图片右侧，值分别为 TTF3-21940, TTF3-21937, TTF3-23316。剩下四个字段installation load, final penetration, temp comp/blow, set/last 10 blows在图片中下位置，值分别为2300kn， 33.5m，21mm，66mm。你应该忽略每个值中的空格
2. 按提交批次合并为一份日报即可
（验收第 10 轮，新数据目录 data-e2e-r10 首次提交）"""

c = Client()
project = json.load(open("projects.json"))["onboarding"]
epoch = c.epoch()
path = "inputs/pile-record-SB07-19.png"
data = open(path, "rb").read()
sha = hashlib.sha256(data).hexdigest()
begin = c.call("material.begin", {
    "project_id": project, "domain_epoch": epoch, "command_id": str(uuid.uuid4()),
    "purpose": "reference", "name": "pile-record-SB07-19.png", "size": len(data), "sha256": sha,
})
upload_id, offset, chunk = begin["upload_id"], begin["offset"], begin["chunk_size"]
while offset < len(data):
    part = data[offset:offset + chunk]
    q = f"project_id={project}&upload_id={upload_id}&offset={offset}&sha256={hashlib.sha256(part).hexdigest()}&domain_epoch={epoch}"
    req = urllib.request.Request(f"{c.base}/materials/chunk?{q}", data=part, method="POST", headers={"Origin": c.base})
    with c.opener.open(req, timeout=120) as r:
        offset = json.loads(r.read())["offset"]
ref = c.call("material.commit", {"project_id": project, "upload_id": upload_id, "domain_epoch": epoch})
print("material", {k: ref[k] for k in ("material_id", "revision", "size", "purpose")})

key = "pile-driving-daily-" + uuid.uuid4().hex[:8]
res = c.call("service.submit", {
    "project_id": project, "service": "domain-onboarding.lifecycle", "version": 1,
    "request_key": key, "interaction_mode": "interactive", "files": [ref],
    "input": {
        "title": "打桩日报", "request": REQUEST, "intent": "create", "frontend": "workbench",
        "repository_request": {"mode": "reuse", "repository": "xfork24/chec-integration", "private": True},
        "delivery_modes": ["interactive"],
    },
})
print("submitted", json.dumps(res, ensure_ascii=False))
json.dump({"request_key": key, **res}, open("request.json", "w"))
