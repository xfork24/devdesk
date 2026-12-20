"""Exit with a line when the newest agent session of the onboarding project has been silent for N seconds
(or its step is no longer running). Usage: stall_check.py <agent-substring> <seconds>"""
import json, sys, time
from rpc import Client
c = Client(); p = json.load(open("projects.json"))["onboarding"]
agent, limit = sys.argv[1], float(sys.argv[2])
while True:
    try:
        s = [x for x in c.call("query.sessions", {"project_id": p, "limit": 10})["sessions"] if agent in x["agent"]][0]
        events, cursor = [], None
        for _ in range(200):  # page to the newest event
            d = c.call("query.session", {"project_id": p, "id": s["id"], **({"cursor": cursor} if cursor else {})})
            events += d.get("events") or []
            cursor = d.get("next_cursor")
            if not cursor:
                break
        last = max([e.get("time") or 0 for e in events] + [s.get("started") or 0]) / 1000
        if s.get("finished"):
            print("session finished", s["id"][:8], s.get("lifecycle")); break
        if time.time() - last > limit:
            print(f"STALL: {agent} session {s['id'][:8]} silent for {int(time.time()-last)}s"); break
    except Exception as e:
        print("check error", str(e)[:200])
    time.sleep(60)
