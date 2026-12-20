"""Proxy-answer driver for round 8 (差旅报销审核): answers clarifications with the standing 口径 (report §4),
approves H1 and the independent development authorization, and stops at anything else (H2/H3 need evidence first).
Every action is logged. Usage: drive.py [seconds]"""
import json, sys, time, uuid
from rpc import Client

ANSWER = ("口径如下：①每条住宿明细代表一晚，按该条单独比对每晚上限；城市名按“北京/北京市”这类写法视为同一城市，只有北京、上海、广州、深圳四个城市"
          "适用 600 元，其他一律 400 元。②餐费按明细日期分天，同一天多笔按提交顺序依次占用当天 100 元额度，先到先用完。③先看日期：日期不在出差起止日期内"
          "（含首尾两天）的明细整笔不予报销，原因“日期不在出差期间”，不再参与额度计算；其次看类型：其他 类原因“不在报销范围”；住宿超限原因“超出住宿上限”，"
          "餐费超限原因“超出餐费上限”；全额可报时 reason 为空字符串。④金额保留两位小数、不四舍五入以外的取整，approved 加 rejected 必须等于原金额；"
          "整单 approved_total、rejected_total 为各行合计。⑤输入不合法时整单失败、不返回结果，错误信息分别为：费用类型不是四种之一“费用类型无效”，"
          "金额小于等于 0 或超过两位小数“金额无效”，结束日期早于开始日期“出差日期无效”，没有明细“没有费用明细”。⑥结果按明细原顺序返回 lines，"
          "每行含 index（从 0 开始）、type、amount、approved、rejected、reason；只有静默调用，没有页面，由我们的报销网站通过接口调用；不涉及文件上传。"
          "⑦首单就用需求里的例子；用例照需求例子和上面的反例写即可。")
AUTO = ("H1 业务定义", "独立研发授权")
c = Client(); p = json.load(open("projects.json"))["onboarding"]; r = json.load(open("request.json"))
base = {"project_id": p, "service": "domain-onboarding.lifecycle", "version": 1, "request_id": r["request_id"]}
end = time.time() + (float(sys.argv[1]) if len(sys.argv) > 1 else 3600); seen = set()
while time.time() < end:
    try:
        g = c.call("service.get", base); i = g.get("interaction")
        if g["status"] in ("completed", "failed", "cancelled"):
            print(time.strftime("%H:%M:%S"), "terminal", g["status"], flush=True); break
        if i and i["interaction_id"] + str(i["revision"]) not in seen:
            label = (i.get("data") or {}).get("label")
            payload = {**base, "interaction_id": i["interaction_id"], "revision": i["revision"], "command_id": "drive-" + uuid.uuid4().hex[:12]}
            if i["actions"] == ["answer"]:
                print(time.strftime("%H:%M:%S"), "QUESTION:", (i.get("data") or {}).get("question", "")[:500].replace("\n", " "), flush=True)
                payload.update(action="answer", answer={"input": ANSWER})
            elif label in AUTO and "approve" in i["actions"]:
                payload.update(action="approve", answer={})
                if (i.get("data") or {}).get("sha256"): payload["sha256"] = i["data"]["sha256"]
            else:
                print(time.strftime("%H:%M:%S"), "NEEDS HUMAN", label, i["actions"], flush=True); seen.add(i["interaction_id"] + str(i["revision"])); time.sleep(20); continue
            out = c.call("service.respond", payload); seen.add(i["interaction_id"] + str(i["revision"]))
            print(time.strftime("%H:%M:%S"), "responded", label or "clarification", payload["action"], "->", out.get("status"), flush=True)
    except Exception as e:
        print(time.strftime("%H:%M:%S"), "ERR", str(e)[:200], flush=True)
    time.sleep(15)
