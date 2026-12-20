"""Proxy-answer driver for the pile-driving run: answers clarifications with the standing 口径 (report §4),
approves H1 and the independent development authorization, and stops at anything else (H2/H3 need evidence first).
Every action is logged. Usage: drive.py [seconds]"""
import json, sys, time, uuid
from rpc import Client

ANSWER = ("口径如下：①四个测量列按带单位原样文本写入，去掉内部空格，kn 统一写成 kN（如 2300kN、33.5m、21mm、66mm），不拆数值列，"
          "不做小数位归一；三个 pile ID 拆成 Pile ID 1/2/3 三列，表内共 9 列：location of work、pilecap reference、Pile ID 1、Pile ID 2、"
          "Pile ID 3、installation load、final penetration、temp comp/blow、set/last 10 blows。②静默模式下置信度不高于 90% 的值照常写入并标"
          "「待人工复核」，确认前日报是可下载的未审核草稿；完全识别不出或图上缺失则留空并标待核，不整行丢弃。③一次提交（一批图片）一个批次、"
          "一份 Excel，文件名 pile-daily-<归属日期>-<批次序号>.xlsx，归属日期取提交日，同日多次提交序号递增、不并单；同一根桩补正重交以最新一次"
          "提交为准，旧批次保留不改；批次撤销仅提交人本人，转正式前可撤销，撤销后保留为「已作废」，转正式后不可撤销。")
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
