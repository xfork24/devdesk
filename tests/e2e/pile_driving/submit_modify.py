"""Submit a change to an onboarded business through the onboarding lifecycle service (intent=modify).

submit_modify.py <previous request.json> <package digest> [request text file] [title] [file ...]
Writes the new request to request.json (the previous one stays archived as request-runN.json).
"""
import json
import sys
import uuid

from rpc import Client
from respond_upload import upload

REQUEST = """打桩日报（piling.report.daily）已上线，但业务页面无法使用：页面不能上传图片（提交时文件为空），没有按服务的交互方式提交，
看不到逐格确认待办、无法作答，也没有日报下载入口。

本次只调整页面，不改业务规则、服务契约、输入输出和已签验收用例：
1. 业务页面改用平台标准服务页面：用 businesses[].services 引用公开服务和版本，去掉业务 entry、顶层 ui 和页面文件。
   标准页面按服务契约提供上传 1..999 张 PNG、交互方式提交、进度、逐格确认作答、日报下载和取消。
2. 服务发起逐格确认交互时，在交互数据 data.prefill 中给出预填答复 {"values": {"<行号>:<字段>": "<当前识别值>"}}，
   让复核人逐格修改后确认；答复格式仍按已签的 answer_schema。
3. 回归：原签的正例、反例和首单全部照旧通过。
（验收第 8 轮：对第 7 轮已上线业务的修改委托）"""


def main():
    previous = json.load(open(sys.argv[1]))
    digest = sys.argv[2]
    request = open(sys.argv[3]).read().strip() if len(sys.argv) > 3 else REQUEST
    title = sys.argv[4] if len(sys.argv) > 4 else "打桩日报页面改用标准服务页面"
    c = Client()
    project = json.load(open("projects.json"))["onboarding"]
    files = [upload(c, project, f) for f in sys.argv[5:]]
    key = "pile-driving-page-" + uuid.uuid4().hex[:8]
    res = c.call("service.submit", {
        "project_id": project, "service": "domain-onboarding.lifecycle", "version": 1,
        "request_key": key, "interaction_mode": "interactive", "files": files,
        "input": {
            "title": title, "request": request, "intent": "modify",
            "frontend": "workbench", "delivery_modes": ["interactive"],
            "target": {"business_id": "piling.report.daily", "baseline_ref": digest},
            "previous_request_id": previous["request_id"],
            "repository_request": {"mode": "reuse", "repository": "xfork24/chec-integration", "private": True},
        },
    })
    print("submitted", json.dumps(res, ensure_ascii=False))
    json.dump({"request_key": key, **res}, open("request.json", "w"))


if __name__ == "__main__":
    main()
