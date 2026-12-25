"""Watch a run without changing it and keep what the verdict needs in run.jsonl.

Steps and managers come from read RPCs. Operator commands and refused tool calls come from
the project databases, opened read-only: a finished run is packed away, so they have to be
taken while it is running. Refusals keep the code and the start of the message, no arguments.
"""
import json
import re
import sqlite3
import time

from host import DOMAINS, Client, listener

SERVICE = "domain-onboarding.lifecycle"
PACKED = "\x1ddevdesk-payload/v1:"
FINISHED = {"completed", "failed", "cancelled", "rejected"}
FAILURE = re.compile(r'"(?:isError|is_error)"\s*:\s*true|"status"\s*:\s*"(?:error|failed)"|"success"\s*:\s*false|"exit_?[cC]ode"\s*:\s*[1-9]')
IDLE_STATES = {"queued", "ready"}
# Commands the platform issues in the submitter's name while it carries out the request.
PLATFORM_COMMANDS = ("domain-configured-start:", "delegation-repository:", "approval-grant:")


class Store:
    """One project's database and its payload files."""

    def __init__(self, data, domain, project):
        self.home = data / domain / "projects" / project
        self.db = sqlite3.connect(f"file:{self.home / 'project.sqlite3'}?mode=ro", uri=True)
        self.seen = {"events": 0, "conversation_events": 0}

    def text(self, value):
        if not isinstance(value, str) or not value.startswith(PACKED):
            return value or ""
        name = value.rsplit(":", 1)[1].strip()
        path = self.home / "payloads/objects" / name[:2] / name[2:4] / name
        return path.read_text(errors="replace") if path.exists() else ""

    def rows(self, table, columns, where):
        # Finished work is moved out of the store, and the next rows take its numbers again.
        last = self.db.execute(f"select coalesce(max(rowid),0) from {table}").fetchone()[0]
        if last < self.seen[table]:
            self.seen[table] = 0
        # A tool call is written when it starts and filled in later, so the last rows are read again.
        found = self.db.execute(f"select rowid,{columns} from {table} where rowid>? and {where} order by rowid",
                                (max(0, self.seen[table] - 500),)).fetchall()
        if found:
            self.seen[table] = found[-1][0]
        return [row[1:] for row in found]

    def operator_commands(self, since):
        for target, kind, detail, at in self.rows("events", "target,kind,detail,time", "detail like '%\"kind\":\"human\"%'"):
            if at >= since:
                own = str(json.loads(self.text(detail) or "{}").get("command_id") or "").startswith(PLATFORM_COMMANDS)
                yield {"kind": "operator", "command": kind, "target": target, "at": at, **({"by": "platform"} if own else {})}

    def refusals(self, since):
        for turn, content, at in self.rows("conversation_events", "turn_id,content,time", "kind='tool'"):
            text = self.text(content)
            if at >= since and refused(text):
                owner = self.db.execute("select client_message_id from turns where id=?", (turn,)).fetchone()
                yield {"kind": "refusal", "execution": owner[0].rsplit(":", 1)[0] if owner else "", "at": at, **reason(text)}


# What a reply repeats about something else: the call's own arguments, the record of an earlier failure,
# and what a check that ran found in a draft.
QUOTED = ("args", "input", "arguments", "execution", "rework", "failure", "diagnostic",
          "checks", "format_schema_error", "content_report_error", "domain_lint_errors")


def refused(text):
    """Whether a tool result reports a failure; the call's own arguments do not count."""
    try:
        value = json.loads(text)
    except ValueError:
        return bool(FAILURE.search(text[:4000]))
    if not isinstance(value, dict):
        return False
    result = {key: item for key, item in value.items() if key not in QUOTED}
    return bool(FAILURE.search(json.dumps(result, ensure_ascii=False))) or bool(reason(text)["code"])


def reason(text):
    """The first error code and message in a tool result, however deeply it is wrapped."""
    try:
        value = json.loads(text)
    except ValueError:
        return {"tool": "", "code": "", "message": text[:160]}
    tool = value.get("toolName") or value.get("tool") or "" if isinstance(value, dict) else ""
    queue = [value]
    while queue:
        item = queue.pop(0)
        if isinstance(item, dict):
            if isinstance(item.get("code"), str) and isinstance(item.get("message"), str):
                return {"tool": tool, "code": item["code"], "message": item["message"][:160]}
            queue.extend(child for key, child in item.items() if key not in QUOTED)
        elif isinstance(item, list):
            queue.extend(item)
        elif isinstance(item, str) and item[:1] == "{":
            try:
                queue.append(json.loads(item))
            except ValueError:
                continue
    return {"tool": tool, "code": "", "message": ""}


class Recorder:
    def __init__(self, run):
        self.run, self.last, self.stores = run, {}, {}
        if run.record.exists():
            for line in run.record.read_text().splitlines():
                row = json.loads(line)
                self.last[self.identity(row)] = self.comparable(row)

    @staticmethod
    def identity(row):
        return row["kind"], row.get("side"), row.get("execution") or row.get("target") or row.get("id"), \
            row["at"] if row["kind"] in ("operator", "refusal") else None, row.get("command")

    @staticmethod
    def comparable(row):
        return {key: value for key, value in row.items() if key != "at"}

    def write(self, row):
        """Append a row only when it says something new about the same thing."""
        row = {"at": int(time.time() * 1000), **row}
        key, value = self.identity(row), self.comparable(row)
        if self.last.get(key) == value:
            return
        self.last[key] = value
        with self.run.record.open("a") as out:
            out.write(json.dumps(row, ensure_ascii=False) + "\n")
        print(time.strftime("%H:%M:%S", time.localtime(row["at"] / 1000)), describe(row), flush=True)

    def steps(self, client, side, root):
        for step in client.call("query.workflow_instance", side, id=root)["runtime"]["steps"]:
            if step["status"] in IDLE_STATES:
                continue
            failure = step.get("failure") or {}
            limit = (step.get("provider_wait") or {}).get("limit")
            self.write({"kind": "step", "side": side, "execution": step["id"], "step": step["step"], "round": step["round"],
                        "sequence": step["sequence"], "session_round": step.get("session_round"), "status": step["status"],
                        "failure": {key: failure[key] for key in ("kind", "code", "effect") if failure.get(key)},
                        "started": step.get("started"), "finished": step.get("finished"), "limited": bool(limit)})

    def manager(self, client, side, owner, root=None):
        """The workflow the manager drives: its own, or `root` unless that still names its planning."""
        found = client.call("query.orchestration", side, owner_id=owner, view="current", workspace_only=False).get("record") or {}
        data = found.get("data") or {}
        if data:
            self.write({"kind": "manager", "side": side, "id": owner, "status": data.get("status"), "epoch": data.get("epoch"),
                        "reason": str(data.get("reason") or "")[:200]})
        return data.get("root_instance_id") or (root if root != data.get("planning_instance_id") else None)

    def poll(self, client):
        pid = listener(self.run.port)
        self.write({"kind": "host", "id": "host", "pid": pid})
        got = client.call("service.get", "onboarding", service=SERVICE, version=1, request_id=self.run.request_id)
        waiting = bool(got.get("interaction"))
        self.write({"kind": "request", "id": self.run.request_id, "status": got["status"], "needs_person": waiting})
        root = self.manager(client, "onboarding", self.run.request_id)
        if root:
            self.steps(client, "onboarding", root)
        for row in client.call("query.workflow_delegation", "onboarding")["items"]:
            if not row["key"].startswith("out:"):
                continue
            ticket = row["value"]
            self.write({"kind": "delegation", "id": ticket["id"], "status": ticket["status"], "revision": ticket["request"]["revision"]})
            if ticket.get("target_owner"):
                other = self.manager(client, "software", ticket["target_owner"], ticket.get("target_root"))
                if other:
                    self.steps(client, "software", other)
        for side, domain in DOMAINS.items():
            store = self.stores.setdefault(side, Store(self.run.data, domain, self.run.projects[side]))
            for row in (*store.operator_commands(self.run.submitted_ms), *store.refusals(self.run.submitted_ms)):
                self.write({"side": side, **row})
        return got["status"]


def describe(row):
    if row["kind"] == "step":
        return f"[{row['side']}] {row['step']} R{row['round']}.{row['sequence']} {row['status']}{'（等模型额度）' if row['limited'] else ''}"
    return " ".join(str(row[key]) for key in ("kind", "side", "command", "code", "status", "pid", "reason") if row.get(key))


def watch(run, every=15):
    recorder, client = Recorder(run), None
    while True:
        try:
            client = client or Client(run)
            if recorder.poll(client) in FINISHED:
                # One more look: the managers close and the last commands land after the request.
                time.sleep(every)
                recorder.poll(client)
                return
        except (OSError, RuntimeError, sqlite3.Error) as error:
            client = None
            recorder.write({"kind": "unreachable", "id": "host", "reason": str(error)[:200]})
        time.sleep(every)
