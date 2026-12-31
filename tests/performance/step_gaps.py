#!/usr/bin/env python3
"""How long each step waited before it was dispatched and before it was accepted, and what for.

  step_gaps.py DATA/<domain>/projects/<id> [--record run.jsonl] [--host-log host.log] [--over 5] [--json]

Reads a project database without changing it, including finished work the Host has packed away.
A step can run once it is queued and every dependency is accepted. The time from there to its dispatch is
split over the causes the records prove; what none of them covers stays unexplained. The database does not
say when the Host was down, so that needs the recording of the run or the log of the launcher."""
import argparse
import bisect
import json
import math
import sqlite3
import sys
from collections import defaultdict
from contextlib import ExitStack, closing
from dataclasses import asdict, dataclass
from datetime import datetime
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "live"))
from export_evidence import feature_database, packed_artifact, read_payload, record_reader  # noqa: E402

FOREVER = 1 << 62
# In this order: when two apply at once, the first one alone would have held the step.
CAUSES = {"host": "Host 停机", "person": "等人", "quota": "等额度", "earlier": "等前一项任务", "capacity": "并发已满",
          "delegation": "等委托",
          "pilot": "等首单和目录发现", "manager": "主管思考", "operator": "等操作员推进", "unknown": "原因不明"}
KINDS = {"dispatch": "派发", "accept": "接纳"}
RESERVED = {"running", "needs_reconciliation"}  # what the capacity check counts, see read_value.rs
PRODUCED = {"awaiting_acceptance", "waiting_confirmation"}
ACCEPTED = {"completed", "skipped"}
ENDED = {"completed", "failed", "cancelled", "rejected"}
UNDER_WAY = {"offered", "received", "admitted", "starting", "running", "answer_pending"}
LIMITS = {"rate_limited", "provider_balance", "provider_unavailable", "provider_timeout"}
TEXT_PAYLOAD = "\x1ddevdesk-payload/v1:"
RECORDS = ("workflow_plan_revision", "workflow_pending_decision", "workflow_human_decision", "workflow_controller",
           "controller_session", "workflow_children", "workflow_driver", "workflow_instance")


@dataclass(frozen=True)
class Gap:
    root: str
    instance: str
    step: str
    execution: str
    kind: str
    ready: int
    ended: int
    open: bool
    causes: dict

    @property
    def wait(self):
        return self.ended - self.ready

    @property
    def cause(self):
        return max(self.causes, key=self.causes.get, default="unknown")


class Source:
    """One database that holds part of the work: the project's own, or the one inside a pack."""

    def __init__(self, live, database, home, feature=None):
        self.live, self.db, self.home = live, database, home
        self.record = record_reader(database, home, feature)

    def text(self, value):
        if not isinstance(value, str) or not value.startswith(TEXT_PAYLOAD):
            return value or ""
        digest = value.rsplit(":", 1)[1].strip()
        loose = self.home / "payloads/objects" / digest[:2] / digest[2:4] / digest
        body = loose.read_bytes() if loose.is_file() else packed_artifact(self.live, self.home, digest)
        if body is None:
            raise ValueError(f"找不到正文 {digest}")
        return body.decode()

    def resolved(self, value):
        """A record with every externalized part put back."""
        if isinstance(value, dict):
            whole = read_payload(self.live, self.db, self.home, value)
            return whole if whole is not value else {key: self.resolved(item) for key, item in value.items()}
        return [self.resolved(item) for item in value] if isinstance(value, list) else value

    def records(self, kind):
        rows = self.db.execute("SELECT id,definition_id,created_at FROM governance_records WHERE type=? ORDER BY rowid", (kind,))
        for identity, definition, at in rows.fetchall():
            yield identity, definition, at, self.resolved(self.record(kind, identity))

    def events(self):
        for detail, at in self.db.execute("SELECT detail,time FROM events WHERE kind='workflow.runtime' ORDER BY id"):
            yield at, json.loads(self.text(detail))


class Facts:
    """Everything the attribution needs, from the project and its packs."""

    def __init__(self, database, stack):
        home = database.parent
        live = stack.enter_context(closing(sqlite3.connect(f"{database.resolve().as_uri()}?mode=ro", uri=True)))
        self.sources = [Source(live, live, home)]
        if live.execute("SELECT 1 FROM sqlite_schema WHERE name='feature_cuts'").fetchone():
            for feature, in live.execute("SELECT feature_id FROM feature_cuts ORDER BY feature_id").fetchall():
                packed = stack.enter_context(feature_database(live, home, feature, require_pack=True))
                self.sources.append(Source(live, packed, home, feature))
        self.shared = home.parents[2] / "core/global.sqlite3" if len(home.parents) > 2 else None
        self.records = {kind: [row for source in self.sources for row in source.records(kind)] for kind in RECORDS}
        self.events = sorted((event for source in self.sources for event in source.events()), key=lambda event: event[0])
        if not self.events:
            raise ValueError(f"{database} 里没有工作流事件")
        self.documents = {}

    def last(self):
        return self.events[-1][0]

    def tickets(self):
        """The delegations this project sent out."""
        for source in self.sources:
            for value, in source.db.execute("SELECT value FROM extension_state WHERE extension_id="
                                            "'devdesk.workflow.delegation.v1' AND key LIKE 'out:%'"):
                yield source.resolved(json.loads(source.text(value)))

    def discovered(self):
        """When a pilot had taken the first order of a release and found the service in the catalog."""
        services = self.shared and self.shared.with_name("domain-services.sqlite3")
        if not services or not services.exists():
            return []
        with closing(sqlite3.connect(f"{services.resolve().as_uri()}?mode=ro", uri=True)) as db:
            return sorted(json.loads(value)["at"] for value, in db.execute("SELECT v FROM entries WHERE kind='discovery' AND v<>'null'"))

    def turns(self, sessions):
        for source in self.sources:
            for session in sessions:
                yield from source.db.execute("SELECT id,started,finished FROM turns WHERE session_id=? AND started IS NOT NULL",
                                             (session,))

    def limits(self, sessions):
        """When a provider refused one of these sessions."""
        for source in self.sources:
            for session in sessions:
                for content, at in source.db.execute(
                        "SELECT content,time FROM conversation_events WHERE session_id=? AND kind='status'", (session,)):
                    text = source.text(content)
                    code = json.loads(text).get("code") if text.startswith("{") else text
                    if code in LIMITS:
                        yield at

    def document(self, reference):
        """A workflow definition, frozen in the project or shared by all of them."""
        if reference not in self.documents:
            self.documents[reference] = self.find_document(reference)
        return self.documents[reference]

    def find_document(self, reference):
        query = "SELECT data FROM source_definitions WHERE type='workflow' AND reference=?"
        for source in self.sources:
            if row := source.db.execute(query, (reference,)).fetchone():
                return source.resolved(json.loads(source.text(row[0])))
        if self.shared and self.shared.is_file():
            with closing(sqlite3.connect(f"{self.shared.resolve().as_uri()}?mode=ro", uri=True)) as shared:
                if row := shared.execute(query, (reference,)).fetchone():
                    return json.loads(row[0])
        raise ValueError(f"找不到工作流定义 {reference}")


class Execution:
    def __init__(self, instance, step):
        self.instance, self.step, self.marks = instance, step, []

    def mark(self, at, status):
        if not self.marks or self.marks[-1][1] != status:
            self.marks.append((at, status))

    def spans(self, statuses, until=FOREVER):
        """The time it spent in any of these states."""
        for index, (at, status) in enumerate(self.marks):
            if status in statuses:
                yield at, self.marks[index + 1][0] if index + 1 < len(self.marks) else until

    def leaves(self, statuses):
        """Every span in these states: (start, end or None). One still open ends when a newer execution takes the step."""
        after = self.instance.replaced(self)
        return [(a, after if b == FOREVER else b) for a, b in self.spans(statuses)]

    def accepted_before(self, at):
        """The last acceptance not after `at`, when the step still stands accepted then."""
        known = [mark for mark in self.marks if mark[0] <= at]
        return known[-1][0] if known and known[-1][1] in ACCEPTED else None


class Instance:
    def __init__(self, identity, root):
        self.id, self.root = identity, root
        self.executions, self.status, self.paused, self.plans = {}, [], [], []

    def apply(self, at, change):
        kind = change.get("kind")
        if kind == "execution":
            row = change["execution"]
            self.executions.setdefault(row["execution_id"], Execution(self, row["step"])).mark(at, row["status"])
        elif kind == "status":
            self.status.append((at, change["value"]))
        elif kind == "paused":
            self.paused.append((at, change["value"]))
        elif kind == "active_plan_revision_id":
            self.plans.append((at, change["value"]))

    def ended(self):
        return bool(self.status) and self.status[-1][1] in ENDED

    def latest(self, step, at):
        """The execution of a step that counted at that moment: a rework replaces the earlier one."""
        known = [e for e in self.executions.values() if e.step == step and e.marks[0][0] <= at]
        return max(known, key=lambda e: e.marks[0][0], default=None)

    def replaced(self, execution):
        """When a rework or a changed plan queued the next execution of the same step, None while this one counts."""
        start = execution.marks[0][0]
        return min((e.marks[0][0] for e in self.executions.values() if e.step == execution.step and e.marks[0][0] > start),
                   default=None)


def windows(marks, holds):
    """The time a value held, from its changes: [(at, value)] -> [(start, end)]."""
    ends = [at for at, _ in marks[1:]] + [FOREVER]
    return [(at, end) for (at, value), end in zip(marks, ends) if holds(value)]


class Attribution:
    def __init__(self, facts, down=()):
        self.facts, self.down = facts, list(down)
        self.instances = {}
        for at, event in facts.events:
            change = event.get("change") or {}
            if change.get("kind") == "workflow.changed":
                instance = self.instances.setdefault(event["instance_id"], Instance(event["instance_id"], event["root_instance_id"]))
                for item in change["changes"]:
                    instance.apply(at, item)
        self.plans = {identity: data["plan"] for identity, _, _, data in facts.records["workflow_plan_revision"]}
        self.decided = {definition: at for _, definition, at, _ in facts.records["workflow_human_decision"]}
        # A workflow started by hand has no driver record. After a change only the last driver is known.
        self.driven = {root for _, root, _, data in facts.records["workflow_driver"] if data["mode"] != "manual"}
        self.managers = self.manager_windows()
        self.discoveries = facts.discovered()
        self.tickets = defaultdict(list)
        for ticket in facts.tickets():
            marks = [(event["at"], event["status"]) for event in ticket.get("events", [])]
            self.tickets[ticket.get("root")] += windows(marks, UNDER_WAY.__contains__)
        self.reserved = defaultdict(list)
        for instance in self.instances.values():
            for execution in instance.executions.values():
                if self.uses_slot(execution):
                    self.reserved[instance.id] += execution.spans(RESERVED)
        self.siblings, self.earlier = {}, {}
        owners = {identity: data.get("owner_id") for identity, _, _, data in facts.records["workflow_instance"]}
        for _, _, _, data in facts.records["workflow_children"]:
            for child in data.get("children", []):
                self.siblings[child] = ([c for c in data["children"] if c != child], data.get("max_concurrency", 1))
                before = (data.get("after") or {}).get(owners.get(child)) or []
                self.earlier[child] = [c for c in data["children"] if owners.get(c) in before]

    def document(self, instance, at):
        plans = [plan for when, plan in instance.plans if when <= at] or [plan for _, plan in instance.plans[:1]]
        if not plans or plans[-1] not in self.plans:
            raise ValueError(f"找不到流程 {instance.id} 当时的计划")
        plan = self.plans[plans[-1]]
        return plan.get("document") or self.facts.document(plan["workflow_ref"])

    def definition(self, execution, at):
        steps = self.document(execution.instance, at)["steps"]
        return next((step for step in steps if step["key"] == execution.step), {})

    def uses_slot(self, execution):
        kind = self.definition(execution, execution.marks[-1][0]).get("executor", {}).get("type")
        return kind in ("agent", "tool")

    def manager_windows(self):
        """Root -> when its manager was thinking, and when it waited for its provider."""
        roots = {identity: data.get("root_instance_id") for identity, _, _, data in self.facts.records["workflow_controller"]}
        sessions = defaultdict(set)
        for _, session, _, data in self.facts.records["controller_session"]:
            sessions[roots.get(data.get("controller_id"))].add(session)
        found = {}
        for root, members in sessions.items():
            turns = sorted((started, finished or FOREVER) for _, started, finished in self.facts.turns(members))
            starts = [started for started, _ in turns]
            waiting = []
            for at in self.facts.limits(members):
                following = bisect.bisect_right(starts, at)
                waiting.append((at, starts[following] if following < len(starts) else FOREVER))
            found[root] = {"manager": turns, "quota": waiting}
        return found

    def person(self, execution, kind, identity):
        """Requests that name this step or none, a paused flow, and a confirmation nobody has requested yet."""
        root, requested = execution.instance.root, []
        for pending, target, at, data in self.facts.records["workflow_pending_decision"]:
            named = (data["request"].get("arguments") or {}).get("execution_id")
            if target == root and named in (None, identity):
                requested.append((at, self.decided.get(pending, FOREVER if data["status"] == "pending" else at)))
        flows = {root, execution.instance.id} & self.instances.keys()
        paused = [span for flow in flows for span in windows(self.instances[flow].paused, bool)]
        if kind == "accept" and not requested:
            requested = list(execution.spans({"waiting_confirmation"}))
        return requested + paused

    def capacity(self, execution, start, end):
        """When every slot this step could take was in use."""
        instance = execution.instance
        family = [i.id for i in self.instances.values() if i.root == instance.root]
        full = []
        if self.uses_slot(execution):
            full += crowded(self.reserved[instance.id], self.limit(instance.id, start), start, end)
            full += crowded([s for i in family for s in self.reserved[i]], self.limit(instance.root, start), start, end)
        others, limit = self.siblings.get(instance.id, ([], None))
        running = [s for i in others if i in self.instances for s in windows(self.instances[i].status, RESERVED.__contains__)]
        return full + (crowded(running, limit, start, end) if limit else [])

    def limit(self, identity, at):
        if identity not in self.instances:
            return None
        return (self.document(self.instances[identity], at).get("scheduling") or {}).get("max_concurrency")

    def gap(self, execution, identity, kind, start, end, until):
        root = execution.instance.root
        found = {"host": self.down, "person": self.person(execution, kind, identity), **self.managers.get(root, {})}
        if root not in self.driven:
            found["operator"] = [(start, end or until)]
        if kind == "dispatch":
            found["capacity"] = self.capacity(execution, start, end or until)
            found["earlier"] = [span for child in self.earlier.get(execution.instance.id, []) if child in self.instances
                                for span in windows(self.instances[child].status, lambda status: status != "completed")]
            if any(tag.startswith("delegation-") and not tag.startswith("delegation-grant")
                   for tag in self.definition(execution, start).get("tags") or []):
                found["delegation"] = self.tickets[root]
            if any(tag.startswith("release-handover:") for tag in self.definition(execution, start).get("tags") or []):
                found["pilot"] = [(start, next((at for at in self.discoveries if at > start), FOREVER))]
        return Gap(root, execution.instance.id, execution.step, identity, kind, start, end or until, end is None,
                   shares(found, start, end or until))

    def dispatch(self, execution, identity, until):
        """From the moment the step could run. None while a dependency is still missing."""
        for queued, left in execution.leaves({"queued"}):
            if left is None and execution.instance.ended():
                continue
            at = until if left is None else left
            if left is not None and execution_status(execution, left) == "cancelled":
                continue
            ready = [queued]
            for key in self.definition(execution, at).get("dependencies", []):
                before = execution.instance.latest(key, at)
                ready.append(before.accepted_before(at) if before else None)
            if None not in ready:
                yield self.gap(execution, identity, "dispatch", max(ready), left, until)

    def gaps(self, until):
        for instance in self.instances.values():
            for identity, execution in instance.executions.items():
                yield from self.dispatch(execution, identity, until)
                for start, left in execution.leaves(PRODUCED):
                    if left is not None or not instance.ended():
                        yield self.gap(execution, identity, "accept", start, left, until)


def execution_status(execution, at):
    return next(status for when, status in reversed(execution.marks) if when <= at)


def crowded(spans, limit, start, end):
    """The parts of [start, end] in which at least `limit` spans overlap."""
    if not limit:
        return []
    points = sorted({start, end, *(p for span in spans for p in span if start < p < end)})
    return [(a, b) for a, b in zip(points, points[1:]) if sum(x <= a and y >= b for x, y in spans) >= limit]


def shares(found, start, end):
    """Split [start, end] over the causes, the first in CAUSES wins, and leave the rest unknown."""
    points = sorted({start, end, *(p for spans in found.values() for span in spans for p in span if start < p < end)})
    totals = defaultdict(int)
    for a, b in zip(points, points[1:]):
        cause = next((c for c in CAUSES if any(x <= a and y >= b for x, y in found.get(c, []))), "unknown")
        totals[cause] += b - a
    return dict(totals)


def host_windows(recordings, logs):
    """When no Host was running, from the recording of a run and from launcher logs."""
    found = []
    for path in recordings:
        rows = [row for row in map(json.loads, path.read_text().splitlines()) if row["kind"] == "host"]
        found += windows([(row["at"], row["pid"]) for row in rows], lambda pid: pid is None)
    marks = []
    for path in logs:
        for line in path.read_text(errors="replace").splitlines():
            if line.startswith('{"type": "host_launcher"'):
                row = json.loads(line)
                if row["event"] in ("started", "exited"):
                    marks.append((round(datetime.fromisoformat(row["time"]).timestamp() * 1000), row["event"]))
    return found + windows(sorted(marks), lambda event: event == "exited")


def gaps(database, down=(), until=None):
    """Every wait of the project, in the order they began."""
    with ExitStack() as stack:
        facts = Facts(Path(database), stack)
        return sorted(Attribution(facts, down).gaps(until or facts.last()), key=lambda gap: gap.ready)


def quantile(values, share):
    return sorted(values)[max(0, math.ceil(share * len(values)) - 1)] if values else 0


def summary(found, over):
    """Totals, and every wait longer than `over` ms or still open."""
    result = {"unexplained_over_60s": sum(gap.causes.get("unknown", 0) > 60_000 for gap in found),
              "causes_ms": {cause: sum(gap.causes.get(cause, 0) for gap in found) for cause in CAUSES}}
    for kind in KINDS:
        waits = [gap.wait for gap in found if gap.kind == kind]
        result[kind] = {"count": len(waits), "p50_ms": quantile(waits, .5), "p95_ms": quantile(waits, .95),
                        "max_ms": max(waits, default=0)}
    result["long"] = [{**asdict(gap), "wait_ms": gap.wait, "cause": gap.cause} for gap in found if gap.open or gap.wait > over]
    return result


def report(result, over):
    for kind, label in KINDS.items():
        row = result[kind]
        print(f"{label}等待 {row['count']} 次：P50 {row['p50_ms']} ms，P95 {row['p95_ms']} ms，最长 {row['max_ms']} ms")
    print("按原因合计：" + "，".join(f"{CAUSES[c]} {ms / 1000:.1f} 秒" for c, ms in result["causes_ms"].items() if ms))
    print(f"原因不明且超过 60 秒：{result['unexplained_over_60s']} 次")
    print(f"超过 {over:g} 秒或仍在等待的 {len(result['long'])} 次：")
    for row in result["long"]:
        clock = datetime.fromtimestamp(row["ready"] / 1000).strftime("%m-%d %H:%M:%S")
        causes = "，".join(f"{CAUSES[c]} {ms / 1000:.1f} 秒" for c, ms in sorted(row["causes"].items(), key=lambda x: -x[1]))
        still = "，到记录末尾仍在等" if row["open"] else ""
        print(f"  {clock} {row['step']} {KINDS[row['kind']]} {row['wait_ms'] / 1000:.1f} 秒{still}：{causes}（{row['execution']}）")


def arguments(values):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("project", type=Path, help="项目目录，或其中的 project.sqlite3")
    parser.add_argument("--record", type=Path, action="append", default=[], help="acceptance.py 写的 run.jsonl，用来识别停机")
    parser.add_argument("--host-log", type=Path, action="append", default=[], help="启动器日志，用来识别停机")
    parser.add_argument("--over", type=float, default=5, metavar="秒", help="列出超过多少秒的等待，默认 5")
    parser.add_argument("--until", type=int, metavar="毫秒", help="观察到什么时刻为止，默认取最后一个事件")
    parser.add_argument("--json", action="store_true")
    return parser.parse_args(values)


def main(values=None):
    options = arguments(values)
    database = options.project / "project.sqlite3" if options.project.is_dir() else options.project
    try:
        found = gaps(database, host_windows(options.record, options.host_log), options.until)
    except (OSError, sqlite3.Error, ValueError) as error:
        raise SystemExit(f"step_gaps: {error}") from error
    result = summary(found, options.over * 1000)
    if options.json:
        print(json.dumps(result, ensure_ascii=False, indent=2))
    else:
        report(result, options.over)
    return 0


if __name__ == "__main__":
    sys.exit(main())
