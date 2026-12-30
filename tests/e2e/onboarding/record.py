"""Watch a run without changing it and keep what the verdict needs in run.jsonl.

Steps and managers come from read RPCs. Operator commands and refused tool calls come from
the project databases, opened read-only: a finished run is packed away, so they have to be
taken while it is running. Refusals keep the code and the start of the message, no arguments.
"""
import gzip
import hashlib
import json
from functools import lru_cache
import re
import sqlite3
import time

from host import DOMAINS, SERVICE, Client, listener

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

    @lru_cache(maxsize=4)
    def history(self, digest):
        if not re.fullmatch("[a-f0-9]{64}", digest):
            raise ValueError("bad history digest")
        with gzip.open(self.home / "history" / (digest + ".json.gz")) as data:
            return json.load(data)

    def text(self, value):
        if isinstance(value, str) and value.startswith("\x1dh:"):
            _, _, block, index = value.split(":")
            row = self.db.execute("select digest from history_blocks where id=?", (int(block),)).fetchone()
            if not row:
                return ""
            try:
                value = self.history(row[0])[int(index)]["body"]
            except (OSError, ValueError, IndexError, KeyError):
                return ""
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

    def records(self, kind):
        for identity, raw in self.db.execute("select id,data from governance_records where type=?", (kind,)):
            yield identity, self.evidence_object(json.loads(self.text(raw) or "{}"))

    def root(self, owner):
        """The workflow of one request, also when no manager drives it."""
        found = [identity for identity, data in self.records("workflow_instance")
                 if data.get("owner_id") == owner and data.get("root_instance_id") == identity]
        return found[-1] if found else None

    def driver(self, root):
        """Who drives a workflow now. The epoch counts how often that was chosen."""
        for identity, data in self.records("workflow_driver"):
            if identity == f"workflow-driver:{root}":
                return {"mode": data.get("mode"), "epoch": data.get("epoch")}
        # A workflow started by hand has no driver record. A finished one has left the store with its record.
        kept = self.db.execute("select 1 from governance_records where type='workflow_instance' and id=?", (root,)).fetchone()
        return {"mode": "manual", "epoch": 0} if kept else None

    def evidence_object(self, value):
        """Unwrap ledger references before projecting only non-content identifiers."""
        if not isinstance(value, dict):
            return {}
        if "$devdesk_history_v1" in value:
            return json.loads(self.text(value["$devdesk_history_v1"]) or "{}")
        if "$devdesk_project_payload_v1" not in value:
            return value
        digest = value["$devdesk_project_payload_v1"].get("sha256", "")
        if not re.fullmatch("[a-f0-9]{64}", digest):
            return {}
        text = self.text(PACKED + digest)
        if not text or hashlib.sha256(text.encode()).hexdigest() != digest:
            return {}
        return json.loads(text)

    def receipts(self, since):
        """Reconcile by identity across polls and pack transitions, without copying text or arguments."""
        sessions, executions, managers = {}, {}, {}
        for identity, kind, raw in self.db.execute(
                "select id,type,data from governance_records where type in "
                "('agent_session','workflow_instance','workflow_controller')"):
            data = self.evidence_object(json.loads(self.text(raw) or "{}"))
            if kind == "workflow_controller":
                managers[data.get("session_id")] = data.get("root_instance_id")
            elif kind == "agent_session":
                sessions[identity.removeprefix("agent-session:")] = data
            else:
                for step in data.get("steps", []):
                    executions[step["id"]] = (identity, data.get("workflow_ref"), step)
        turns = dict(self.db.execute("select id,started from turns where started>=?", (since,)))
        for identity, raw in self.db.execute(
                "select id,data from governance_records where type='controller_tool_call'"):
            record = self.evidence_object(json.loads(self.text(raw) or "{}"))
            turn = record.get("turn_id")
            if turn not in turns:
                continue
            at = turns[turn]
            method = record.get("method")
            if method not in ("workflow.decision.accept", "workflow.step.accept", "workflow.step.dispatch"):
                continue
            args = self.evidence_object(record.get("arguments"))
            receipt = self.evidence_object(record.get("receipt"))
            yield dict(project=self.home.name, session=record["session_id"], turn=turn, call=record["call_id"],
                       event=identity, at=at, method=method, epoch=record.get("epoch"),
                       state="controller_" + record["status"] if args and (receipt or record.get("error"))
                       else "evidence_incomplete",
                       workflow=args.get("instance_id"), execution=args.get("execution_id"),
                       plan=args.get("plan_revision_id"), expected_revision=args.get("expected_revision"),
                       expected_step_revision=args.get("expected_step_revision"),
                       control_version=args.get("control_version"), applied_version=receipt.get("control_version"),
                       decision=receipt.get("confirmation_id"), owner=receipt.get("acceptance_owner"),
                       next_action=receipt.get("next_action"))
        sql = """select e.id,e.turn_id,e.session_id,t.client_message_id,e.kind,e.content,e.time
                 from conversation_events e join turns t on t.id=e.turn_id
                 where e.time>=? and e.kind in ('tool','assistant','status') order by e.rowid"""
        for eid, turn, session, message, kind, packed, at in self.db.execute(sql, (since,)):
            execution = (message or "").rsplit(":", 1)[0]
            workflow, flow, step = executions.get(execution, (None, None, {}))
            if session in managers:
                workflow, execution = managers[session], None
            binding = sessions.get(session, {})
            text = self.text(packed)
            row = dict(project=self.home.name, workflow=workflow, execution=execution, session=session,
                       turn=turn, at=at, background=(flow or "").startswith("builtin-devdesk-workflow-finding-diagnosis:"),
                       model=binding.get("model_ref"), harness=binding.get("harness_ref"),
                       agent=binding.get("agent_revision_id"), sequence=step.get("sequence"))
            if not text:
                yield dict(row, event=eid, state="evidence_incomplete")
            elif kind == "tool":
                try:
                    tool = json.loads(text)
                except ValueError:
                    tool = {}
                call = tool.get("toolCallId") or tool.get("call_id") if isinstance(tool, dict) else None
                if not call:
                    yield dict(row, event=eid, state="evidence_incomplete")
                    continue
                phase = tool.get("type")
                if phase == "tool_execution_start":
                    state = "started"
                elif phase == "tool_execution_end" or ("result" in tool and "isError" in tool):
                    state = "refused" if refused(text) else "finished"
                else:
                    continue
                args = tool.get("args") or {}
                versions = {k: args[k] for k in ("expected_revision", "expected_step_revision", "control_version")
                            if isinstance(args, dict) and isinstance(args.get(k), int)}
                yield dict(row, state=state, call=call, tool=tool.get("toolName"), versions=versions,
                           code=reason(text)["code"] if state == "refused" else None)
            elif kind == "assistant":
                yield dict(row, event=eid, state="assistant", bytes=len(text.encode()), chars=len(text),
                           sha256=hashlib.sha256(text.encode()).hexdigest())
            elif text in ("completed", "cancelled", "aborted", "failed", "max_tokens", "rate_limited"):
                yield dict(row, event=eid, state=text)
            elif text.startswith("{"):
                code = reason(text)["code"]
                if code in ("rate_limited", "provider_balance", "provider_unavailable", "provider_timeout"):
                    yield dict(row, event=eid, state=code)
        for eid, target, name, detail, at in self.db.execute(
                "select id,target,kind,detail,time from events where time>=? and kind in "
                "('workflow.decision.accept','workflow.step.accept','workflow.step.dispatch')", (since,)):
            payload = json.loads(self.text(detail) or "{}")
            actor = payload.get("actor") or {}
            yield dict(event=eid, project=self.home.name, workflow=target, at=at, state=name,
                       actor=actor.get("kind"), command=payload.get("command_id"), epoch=actor.get("epoch"))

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


def receipt_key(row):
    return tuple(row.get(k) for k in ("project", "session", "turn", "call", "event", "state"))


def receipt_counts(rows):
    """Independent of the five verdict rules. Delayed start/end reports can arrive out of order."""
    counts = {side: {"completed": 0, "refused": 0, "unmatched": 0} for side in ("business", "diagnosis")}
    calls, missing = {}, set()
    for row in rows:
        phase = row["state"]
        side = "diagnosis" if row.get("background") else "business"
        if phase == "evidence_incomplete":
            missing.add((side, row.get("event")))
        if phase in ("started", "refused", "finished"):
            key = side, row["project"], row["session"], row["turn"], row["call"]
            calls.setdefault(key, set()).add(phase)
    for (side, *_), phases in calls.items():
        result = ("completed" if phases == {"started", "finished"} else
                  "refused" if phases == {"started", "refused"} else "unmatched")
        counts[side][result] += 1
    for side, _ in missing:
        counts[side]["unmatched"] += 1
    return counts


def tickets(rows, request):
    """The delegations of this request. A project keeps those of earlier requests."""
    return [row["value"] for row in rows if row["key"].startswith("out:") and row["value"].get("owner", request) == request]


class Recorder:
    def __init__(self, run):
        self.run, self.last, self.stores, self.started = run, {}, {}, None
        self.sidecar = run.record.with_name("receipts.jsonl")
        self.receipts = set()
        if self.sidecar.exists():
            for line in self.sidecar.read_text().splitlines():
                self.receipts.add(receipt_key(json.loads(line)))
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

    def store(self, side):
        if side not in self.stores:
            self.stores[side] = Store(self.run.data, DOMAINS[side], self.run.projects[side])
        return self.stores[side]

    def driven(self, root):
        if found := self.store("onboarding").driver(root):
            self.write({"kind": "driver", "side": "onboarding", "id": root, **found})

    def poll(self, client):
        pid = listener(self.run.port)
        self.write({"kind": "host", "id": "host", "pid": pid})
        got = client.call("service.get", "onboarding", service=SERVICE, version=1, request_id=self.run.request_id)
        waiting = bool(got.get("interaction"))
        self.write({"kind": "request", "id": self.run.request_id, "status": got["status"], "needs_person": waiting})
        root = self.manager(client, "onboarding", self.run.request_id) or self.started or self.store("onboarding").root(self.run.request_id)
        if root:
            self.started = root
            self.driven(root)
            self.steps(client, "onboarding", root)
        for ticket in tickets(client.call("query.workflow_delegation", "onboarding")["items"], self.run.request_id):
            self.write({"kind": "delegation", "id": ticket["id"], "status": ticket["status"], "revision": ticket["request"]["revision"]})
            if ticket.get("target_owner"):
                other = self.manager(client, "software", ticket["target_owner"], ticket.get("target_root"))
                if other:
                    self.steps(client, "software", other)
        for side in DOMAINS:
            store = self.store(side)
            with self.sidecar.open("a") as out:
                for receipt in store.receipts(self.run.submitted_ms):
                    identity = receipt_key(receipt)
                    if identity not in self.receipts:
                        out.write(json.dumps(receipt, ensure_ascii=False) + "\n")
                        self.receipts.add(identity)
            for row in (*store.operator_commands(self.run.submitted_ms), *store.refusals(self.run.submitted_ms)):
                self.write({"side": side, **row})
        return got["status"]


def describe(row):
    if row["kind"] == "step":
        return f"[{row['side']}] {row['step']} R{row['round']}.{row['sequence']} {row['status']}{'（等模型额度）' if row['limited'] else ''}"
    return " ".join(str(row[key]) for key in ("kind", "side", "command", "code", "status", "mode", "pid", "reason") if row.get(key))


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
