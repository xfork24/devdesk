"""What a request went through, read from the records of either host and brought to one form.

The rows come from the databases, never from what a host says about itself. A line of a trace is
`[event, phase, state, reason]` without ids, times, nodes and counters. Whatever a host records
differently is left out under a name that `left_out` in tests/fixtures/parity/expected.json has to
list with its reason.
"""

import json
import sqlite3

NAMES = {
    "request.accepted": "accepted",
    "request.started": "started",
    "request.progress": "step",
    "progress": "step",
    "file.available": "file",
    "interaction.required": "question",
    "interaction.resolved": "answer",
    "effect.deferred": "deferred",
    "request.blocked": "blocked",
    "request.cancelling": "cancelling",
    "request.completed": "completed",
    "request.failed": "failed",
    "request.cancelled": "cancelled",
    # Steps of a cluster that say what they did.
    "child.accepted": "step",
    "child.observed": "step",
    "child.adopted": "step",
    "transaction.required": "step",
}
# The phases in which the handler looks whether its child has ended.
LOOKS = "looking"
OVER = ("completed", "failed", "cancelled")
ENDS = (*OVER, "blocked", "deferred")


class Trace:
    """Collects the lines, and which differences between the hosts it met."""

    def __init__(self):
        self.lines, self.children, self.met = [], {}, set()
        self.looked = False

    def met_with(self, name):
        self.met.add(name)

    def add(self, event, phase, status, reason=None):
        state = "working" if status in ("queued", "running") and event != "accepted" else status
        if event == "started" and any(line[0] == "started" for line in self.lines):
            return self.met_with("claims")
        # Only a look may lead back to the phase before it. Any other step that is repeated stays.
        back, self.looked = self.looked and self.lines[-1][1] == phase, phase == LOOKS
        if self.looked or (back and event == "step"):
            return self.met_with("looks")
        return self.lines.append([event, phase, state, reason])


def name(call):
    """A later call under the same key is another child."""
    again = call["call_revision"]
    return call["call_key"] if again == 1 else f"{call['call_key']}:{again}"


def family(trace, request):
    """The private children of a cluster live inside the request."""
    for child in (request.get("child"), *(request.get("children") or [])):
        if child:
            lines = trace.children.setdefault(name(child), [["accepted", None]])
            if child["status"] in OVER and len(lines) == 1:
                lines.append([child["status"], (child.get("error") or {}).get("code")])


def cluster(rows):
    """From `runtime_history`: each event with the whole request after it."""
    trace = Trace()
    for event, request in rows:
        family(trace, request)
        kind, status = event["type"], event["status"]
        phase = (request.get("progress") or {}).get("phase")
        if kind == "effect.prepared":
            trace.met_with("intents")
            continue
        if kind in ("child.progress", "child.waiting", "child.question", "child.completed"):
            trace.met_with("children")
            continue
        if kind.startswith(("transaction.", "saga.", "agent.", "tool.", "delivery.")):
            if kind != "transaction.required":
                if status == "cancelling" and trace.lines[-1][2] != "cancelling":
                    trace.add("cancelling", phase, status)
                elif status in OVER:
                    trace.add(status, phase, status)
                else:
                    trace.met_with("ledger")
                continue
        reason = None
        if NAMES[kind] in ENDS:
            error = request.get("last_step_error" if NAMES[kind] == "deferred" else "error")
            reason = (error or {}).get("code")
        trace.add(NAMES[kind], phase, status, reason)
    return trace


def timeline(rows):
    """Every event of a cluster with its state, for what only a cluster has. A repeated start is
    another claim, and a repeated look at a target says nothing new."""
    lines = []
    for event, _ in rows:
        kind = event["type"]
        state = "working" if event["status"] == "running" else event["status"]
        again = kind == "request.started" and [kind, state] in lines
        if not again and lines[-1:] != [[kind, state]]:
            lines.append([kind, state])
    return lines


def development(rows, request, children):
    """From the ledger of a development Host: its events, the request as it is stored now, and the
    histories of its private children by their keys."""
    trace = Trace()
    phase, before, open_intent, news = None, None, False, False
    for event in rows:
        kind, status, detail = event["type"], event["status"], event.get("detail") or {}
        if kind == "progress" and not open_intent and news and detail.get("phase", phase) == phase:
            # The children it waited for have come to rest. The step itself is recorded already.
            trace.met_with("wakes")
            news = False
            continue
        news = kind == "call.progress"
        if kind == "progress" and not open_intent:
            # Intent is not committed progress. A successful step may carry its
            # own detail (e.g. an interaction id) instead of a phase.
            open_intent, before = True, phase
            phase = (detail.get("attempt") or {}).get("phase", phase)
            trace.met_with("intents")
            continue
        if kind == "call.progress":
            trace.met_with("children")
            continue
        if kind == "message":
            if detail.get("retryable"):
                open_intent, phase = False, before if open_intent else phase
                trace.add("deferred", phase, status, detail["code"])
            elif status == "blocked" and "code" in detail:
                open_intent, phase = False, before if open_intent else phase
                trace.add("blocked", phase, status, detail["code"])
                trace.met_with("stops")
            elif "action" in detail:
                trace.met_with("ledger")
            else:
                trace.met_with("notes")
            continue
        name = NAMES[kind]
        if name in ("failed", "blocked", "cancelling") and open_intent:
            phase = before
        if name != "started":
            open_intent = False
        reason = detail.get("code") if name in ENDS else None
        if name in OVER and not reason:
            # The error of an earlier stop stays on the request, the last event does not repeat it.
            reason = (request.get("error") or {}).get("code")
        trace.add(name, phase, status, reason)
    for key, child in children.items():
        # A child of its own is accepted like every request, and ends with its own error.
        names = [NAMES.get(event["type"]) for event in child["events"]]
        code = (child["request"].get("error") or {}).get("code")
        trace.children[key] = [
            [name, code if name in OVER else None] for name in names if name in ("accepted", *OVER)
        ]
    return trace


class Ledger:
    """The databases of a development Host."""

    def __init__(self, root):
        self.root = root
        [self.path] = root.rglob("domain-services.sqlite3")

    def query(self, text, *args, path=None):
        with sqlite3.connect(f"file:{path or self.path}?mode=ro", uri=True, timeout=20) as db:
            return db.execute(text, args).fetchall()

    def request(self, rid):
        return json.loads(self.query("SELECT body FROM requests WHERE id=?", rid)[0][0])

    def events(self, rid):
        rows = self.query("SELECT body FROM events WHERE request=? ORDER BY seq", rid)
        return [json.loads(body) for (body,) in rows]

    def children(self, rid):
        """By the key that the parent gave them."""
        return {
            name(call): {
                "events": self.events(call["child"]),
                "request": self.request(call["child"]),
            }
            for call in self.request(rid).get("calls") or []
        }
