"""Round 8, cycle 1: a new business, submitted the way an operator does (service.submit on the lifecycle service)."""
import json, uuid
from rpc import Client

REQUEST = """我们公司要接入一个“差旅报销审核”业务：员工出差回来后，由我们的报销网站（外部系统）把报销单提交给这个服务，服务静默审核，直接返回审核结果，不需要人工交互。

报销单包含：员工工号 employee_id、出差城市 city、出差起止日期 start_date 和 end_date（YYYY-MM-DD，含首尾两天）、以及若干费用明细 items。每条明细有 type（住宿、餐费、交通、其他 四选一）、amount（人民币元，最多两位小数）、date（YYYY-MM-DD）。

审核规则：
1. 住宿按晚计，每晚上限：北京、上海、广州、深圳 600 元，其他城市 400 元。超出部分不予报销。
2. 餐费每天上限 100 元（同一天多笔合计），超出部分不予报销。
3. 交通全额报销。
4. 其他 类费用一律不予报销，原因写“不在报销范围”。
5. 明细日期不在出差起止日期之内的，整笔不予报销，原因写“日期不在出差期间”。

返回结果：每条明细的可报销金额 approved 和不予报销金额 rejected（两者相加等于原金额），以及不予报销的原因 reason；另给出整单的 approved_total 和 rejected_total。

例子：员工 E1001 去上海出差 2026-12-01 至 2026-12-03，明细：住宿 700（12-01）、住宿 500（12-02）、餐费 80（12-01）、餐费 60（12-01）、交通 35.5（12-02）、其他 20（12-03）、餐费 50（12-05）。
结果：住宿 700 → 可报 600、不予 100（超出住宿上限）；住宿 500 → 全额可报；12-01 两笔餐费合计 140 → 第一笔 80 全额可报，第二笔 60 可报 20、不予 40（超出餐费上限）；交通 35.5 全额可报；其他 20 不予报销（不在报销范围）；12-05 的餐费 50 不予报销（日期不在出差期间）。整单 approved_total 1235.5，rejected_total 210。
（验收第 8 轮，新数据目录 data-e2e-r8 首次提交）"""

c = Client()
project = json.load(open("projects.json"))["onboarding"]
key = "travel-expense-" + uuid.uuid4().hex[:8]
res = c.call("service.submit", {
    "project_id": project, "service": "domain-onboarding.lifecycle", "version": 1,
    "request_key": key, "interaction_mode": "interactive",
    "input": {
        "title": "差旅报销审核", "request": REQUEST, "intent": "create", "frontend": "external",
        "repository_request": {"mode": "reuse", "repository": "xfork24/chec-integration", "private": True},
        "delivery_modes": ["none"],
    },
})
print("submitted", json.dumps(res, ensure_ascii=False))
json.dump({"request_key": key, **res}, open("request.json", "w"))
