"""I1 to I11 of the acceptance plan, read from outside of the runtime.

Plain SQL in a read-only transaction, the ledgers of the targets, the bytes in the object store and
what the clients wrote down. Nothing here calls a function of the runtime or of its schema.

    facts = load(sql, targets=..., store=..., clients=...)
    assert not violations(facts)

`runtime_invariants_planted.py` shows for each of them that a wrong state is reported.
"""

import base64
import contextlib
import hashlib
import json
import sqlite3
import subprocess
import tempfile
import urllib.parse
from collections import Counter, defaultdict
from pathlib import Path

ENDED = ("completed", "failed", "cancelled")
# Operations of the targets in tests/fixtures/domain-services/saga that undo another one.
REVERSE = ("refund", "release", "void", "return", "restore")
IN_FLIGHT = ("permitted", "sent", "conflict", "unknown")

# One document, so that every part of it belongs to the same moment.
QUERY = """
WITH h AS (
 SELECT e.scope,e.cursor,e.request_id id,e.revision,e.event->>'type' kind,e.event->>'status' status,
  (e.event->>'epoch')::int epoch,(e.event->>'step')::int step,(e.event->>'time_ms')::bigint at,
  (e.event->>'cursor')::bigint said_cursor,(e.event->>'revision')::bigint said_revision,
  e.event->>'node' node,c.v->>'until' until,c.v->>'status' kept_status,c.v->'result' result
 FROM runtime_events e LEFT JOIN runtime_events b
  ON b.scope=e.scope AND b.request_id=e.request_id AND b.revision=e.base,
 LATERAL (SELECT CASE WHEN e.base IS NULL THEN e.checkpoint ELSE jsonb_build_object(
   'until',CASE WHEN e.checkpoint->'u' ? 'until' THEN NULL
     ELSE coalesce(e.checkpoint#>'{s,until}',b.checkpoint->'until') END,
   'status',coalesce(e.checkpoint#>'{s,status}',b.checkpoint->'status'),
   'result',CASE WHEN e.checkpoint->'d' ? 'result' THEN '"changed inside"'
     ELSE coalesce(e.checkpoint#>'{s,result}',b.checkpoint->'result') END) END v) c)
SELECT json_build_object(
 'scopes',(SELECT coalesce(json_agg(a),'[]') FROM (SELECT scope,cursor,enabled,ledger_format FROM runtime_authority) a),
 'submissions',(SELECT coalesce(json_agg(s),'[]') FROM (SELECT scope,key,body#>>'{receipt,request_id}' id
   FROM runtime_record WHERE kind='submission') s),
 'requests',(SELECT coalesce(json_agg(r),'[]') FROM (SELECT scope,key id,body->>'status' status,
   (body->>'revision')::bigint revision,(body->>'epoch')::int epoch,body->'input' input,body->'result' result,
   body->'files' files,body->'error' error,body->>'pending' pending,body->'interaction' interaction,
   body->'saga_next' next,body->'saga_ops' names,body ? 'saga_order' saga,body->'child' child,
   body->'children' children,body->'round' round,body->'undo' undo,body->>'parent' parent,(due IS NOT NULL) timed,
   body->'pending_transactions' pending_transactions
   FROM runtime_record WHERE kind='request') r),
 'delegated',(SELECT coalesce(json_agg(d),'[]') FROM (SELECT scope,body->>'request_id' id
   FROM runtime_record WHERE kind='delegate_in') d),
 'events',(SELECT coalesce(json_agg(h ORDER BY scope,cursor),'[]') FROM h),
 'archives',(SELECT coalesce(json_agg(a),'[]') FROM (SELECT scope,key id,body FROM runtime_record
   WHERE kind='archive' AND body?'sha256') a),
 'objects',(SELECT coalesce(json_agg(o),'[]') FROM (SELECT scope,key digest,body->>'state' state,
   body->>'physical' physical,(body->>'size')::bigint size FROM runtime_record WHERE kind='object') o),
 'ledgers',(SELECT coalesce(json_agg(l),'[]') FROM (SELECT scope,body FROM runtime_record
   WHERE kind='meta' AND key='transactions') l),
 'rows',(SELECT coalesce(json_agg(f),'[]') FROM (SELECT scope,bucket,key,body FROM runtime_fact
   WHERE bucket IN ('operations','permits','attempts','disputes','holds')) f),
 'now',(extract(epoch FROM clock_timestamp())*1000)::bigint)
"""


def psql(container, user="postgres"):
    """Runs SQL in the disposable database."""

    def run(text):
        done = subprocess.run(
            ["docker", "exec", "-i", container, "psql", "-X", "-U", user, "-Atq", "-v", "ON_ERROR_STOP=1"],
            input=text,
            text=True,
            check=False,
            capture_output=True,
        )
        assert done.returncode == 0, done.stderr
        return done.stdout.strip()

    return run


def ledger(raw):
    """The operations and holds of both layouts of the ledger, by scope."""
    found = defaultdict(lambda: {"operations": {}, "holds": {}})
    split = {s["scope"] for s in raw["scopes"] if s["ledger_format"] == 2}
    for row in raw["ledgers"]:
        if row["scope"] not in split and isinstance(row["body"], dict):
            for part in ("operations", "holds"):
                found[row["scope"]][part] = row["body"].get(part) or {}
    parts = defaultdict(dict)
    for row in raw["rows"]:
        if row["scope"] in split:
            parts[row["scope"], row["bucket"]][row["key"]] = row["body"]
    for scope in split:
        found[scope]["holds"] = parts[scope, "holds"]
        for key, body in parts[scope, "operations"].items():
            review = dict(parts[scope, "disputes"].get(key) or {})
            review["attempts"] = parts[scope, "attempts"].get(key) or {}
            found[scope]["operations"][key] = body | {"review": review}
    return found


TABLES = {
    "arrival": "SELECT key,attempt,action,op,at FROM arrival ORDER BY rowid",
    "postings": "SELECT key,receipt,action,subject,units,original FROM postings ORDER BY rowid",
    "holds": "SELECT key,subject,until_ms,state FROM holds",
    "slots": "SELECT item,qty FROM slots",
    "account": "SELECT key,fee,manual_refunds FROM account",
}


def book(path):
    """The target's own ledger, opened for reading only."""
    with contextlib.closing(sqlite3.connect(f"file:{path}?mode=ro", uri=True)) as store:
        store.row_factory = sqlite3.Row
        return {name: [dict(row) for row in store.execute(q)] for name, q in TABLES.items()}


def fetch(store, paths):
    """The bytes behind these paths, straight from the object store. None: it is not there."""
    if not paths:
        return {}
    with tempfile.TemporaryDirectory() as tmp:
        home = Path(tmp)
        config = home / "curl"
        config.touch(mode=0o600)
        lines = [f'user = "{store["access"]}:{store["secret"]}"', 'aws-sigv4 = "aws:amz:us-east-1:s3"']
        lines += ["silent", "fail", "parallel", 'noproxy = "*"']
        for n, path in enumerate(paths):
            lines += [f'url = "{store["bucket"]}/{path}"', f'output = "{home / str(n)}"']
        config.write_text("\n".join(lines))
        subprocess.run(["curl", "-q", "--config", config], check=False, capture_output=True)
        return {
            path: (home / str(n)).read_bytes() if (home / str(n)).exists() else None
            for n, path in enumerate(paths)
        }


def load(sql, targets=None, store=None, clients=None, feeds=None, visits=None, handling=None, plant=""):
    """Everything that is judged, of one moment. `plant` changes the database for this reading only
    and is undone; without it the transaction may not write.

    targets   {name: path of its database}
    store     {"bucket","access","secret"} of the object store
    clients   [{"key","id","input","result","status"}] what a caller had confirmed, kept outside
    feeds     {scope: [events]} what a subscriber read from the beginning, see `follow`
    visits    [{"by","of","method","answer"}] of each tenant to the data of the others, see `visit`
    handling  {request: answer of service.get} for what is still open, see `opened`
    """
    begin = "BEGIN;" + plant + ";" if plant else "BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY;"
    facts = json.loads(sql(f"{begin}\n{QUERY};\nROLLBACK;"))
    facts["ledger"] = ledger(facts)
    facts["targets"] = {name: book(path) for name, path in (targets or {}).items()}
    facts.update(clients=clients or [], feeds=feeds or {}, visits=visits or [], handling=handling or {})
    if store:
        wanted = [f"{o['scope']}/{o['physical']}" for o in facts["objects"] if o["state"] == "pinned"]
        facts["bytes"] = fetch(store, wanted)
    return facts


def timelines(facts):
    lines = defaultdict(list)
    for event in facts["events"]:
        lines[event["scope"], event["id"]].append(event)
    for line in lines.values():
        line.sort(key=lambda e: e["revision"])
    return lines


def one_request_per_key(f):
    """I1. One key names one request, for the ledger and for every caller."""
    owners = Counter((s["scope"], s["id"]) for s in f["submissions"])
    for (_, rid), count in owners.items():
        if count != 1:
            yield f"request {rid} has {count} keys"
    inner = {(d["scope"], d["id"]) for d in f["delegated"]}
    for r in f["requests"]:
        if (r["scope"], r["id"]) not in owners and (r["scope"], r["id"]) not in inner and not r["parent"]:
            yield f"request {r['id']} came without a key"
    told, sent = defaultdict(set), defaultdict(set)
    for c in f["clients"]:
        place = (c.get("scope"), c["key"])
        told[place].add(c["id"])
        sent[place].add(json.dumps(c["input"], sort_keys=True))
    for (_, key), ids in told.items():
        if len(ids) != 1:
            yield f"key {key} was answered with {sorted(ids)}"
    for (_, key), inputs in sent.items():
        if len(inputs) != 1:
            yield f"key {key} was accepted with {len(inputs)} different inputs"


def one_end(f):
    """I2. A request ends at most once, and what it ended with stays."""
    ends = {}
    for (scope, rid), line in timelines(f).items():
        end = next((e for e in line if e["status"] in ENDED), None)
        if not end:
            continue
        ends[scope, rid] = end
        for later in line[line.index(end) + 1 :]:
            if later["status"] != end["status"]:
                yield f"{rid} ended {end['status']} and became {later['status']} at {later['revision']}"
            if later["result"] != end["result"]:
                yield f"{rid} has another result since revision {later['revision']}"
        said = [e for e in line if e["kind"] in ("request.completed", "request.failed", "request.cancelled")]
        if len(said) > 1:
            yield f"{rid} ended {len(said)} times"
    for r in f["requests"]:
        end = ends.get((r["scope"], r["id"]))
        if end and (r["status"], r["result"]) != (end["status"], end["result"]):
            yield f"{r['id']} is stored as {r['status']} with another result than it ended with"
        if not end and r["status"] in ENDED and any(e["id"] == r["id"] for e in f["events"]):
            yield f"{r['id']} is stored as {r['status']} and never ended"


def one_owner(f):
    """I3. Epochs only grow, each step is committed once, and an old epoch commits nothing."""
    for (_, rid), line in timelines(f).items():
        if [e["revision"] for e in line] != list(range(1, len(line) + 1)):
            yield f"{rid} has revisions {[e['revision'] for e in line][:9]}"
        for before, e in zip(line, line[1:]):
            where = f"{rid} revision {e['revision']} ({e['kind']})"
            if e["kind"] == "request.started":
                if e["epoch"] != before["epoch"] + 1:
                    yield f"{where} took epoch {e['epoch']} after {before['epoch']}"
                if before["status"] == "running" and before["until"] and e["at"] < int(before["until"]):
                    yield f"{where} began while the lease before it was valid"
            elif e["epoch"] != before["epoch"]:
                yield f"{where} was committed by epoch {e['epoch']}, the owner is {before['epoch']}"
            if e["step"] not in (before["step"], before["step"] + 1):
                yield f"{where} went from step {before['step']} to {e['step']}"
        if len({e["cursor"] for e in line}) != len(line):
            yield f"{rid} has two events at one place"
    for r in f["requests"]:
        line = timelines_of(f, r)
        if line and (r["revision"], r["epoch"]) != (line[-1]["revision"], line[-1]["epoch"]):
            yield f"{r['id']} is stored at {r['revision']}/{r['epoch']}, its last event is {line[-1]['revision']}/{line[-1]['epoch']}"


def timelines_of(f, r):
    lines = f.get("lines")
    if lines is None:
        lines = f["lines"] = timelines(f)
    return lines.get((r["scope"], r["id"]), [])


def operations(f):
    """Every operation of every scope, with what its request calls it."""
    names = {r["id"]: r["names"] or {} for r in f["requests"]}
    for scope, book in f["ledger"].items():
        for key, op in book["operations"].items():
            meta = names.get(op["owner"], {}).get(key) or {}
            yield scope, key, op, meta


def one_effect(f):
    """I4. The target's own entries: each belongs to one operation, and nothing took effect twice."""
    known = {}
    for scope, key, op, meta in operations(f):
        known[key] = (scope, op, meta)
    for target, book in f["targets"].items():
        undone = Counter()
        for p in book["postings"]:
            if p["action"] in REVERSE and p["original"]:
                undone[p["original"]] += p["units"]
        alive = defaultdict(list)
        for p in book["postings"]:
            if p["key"] not in known:
                yield f"{target} posted {p['action']} {p['units']} for {p['subject']}, which nobody ordered"
                continue
            scope, op, meta = known[p["key"]]
            if op["stage"] in ("applied", "closed") and op.get("applied") not in (p["units"], None):
                yield f"{target} posted {p['units']} for {p['key'][:8]}, the ledger says {op.get('applied')}"
            if p["action"] not in REVERSE and undone[p["receipt"]] < p["units"]:
                alive[p["subject"], p["action"], meta.get("name")].append(p["units"])
        for (subject, action, name), units in alive.items():
            if len(units) > 1:
                yield f"{target} has {len(units)} valid entries {action} ({name}) of {subject}: {units}"


def balances(f):
    """I5. Never more back than was taken, no negative stock, no reservation that nobody ends."""
    status = {r["id"]: r["status"] for r in f["requests"]}
    for target, book in f["targets"].items():
        for slot in book["slots"]:
            if slot["qty"] < 0:
                yield f"{target} has {slot['qty']} of {slot['item']}"
        extra = {a["key"]: a["fee"] + a["manual_refunds"] for a in book["account"]}
        back = Counter()
        for p in book["postings"]:
            if p["action"] == "refund":
                back[p["original"]] += p["units"]
        for p in book["postings"]:
            if p["action"] == "charge" and back[p["receipt"]] + extra.get(p["key"], 0) > p["units"]:
                yield f"{target} took {p['units']} from {p['subject']} and gave back {back[p['receipt']]}"
        for hold in book["holds"]:
            owner = next(
                (h["holds"][hold["key"]]["owner"] for h in f["ledger"].values() if hold["key"] in h["holds"]),
                None,
            )
            if hold["state"] == "held" and hold["until_ms"] > f["now"] and status.get(owner) in (None, *ENDED):
                yield f"{target} still keeps {hold['key'][:8]} for {hold['subject']}, whose order is over"
    for scope, books in f["ledger"].items():
        taken = Counter()
        for op in books["operations"].values():
            origin = op["spec"].get("reverse") or op["spec"].get("refunds")
            if origin:
                open_part = op["spec"]["units"] if op["stage"] in IN_FLIGHT else op.get("applied") or 0
                taken[origin] += open_part
        for origin, units in taken.items():
            forward = books["operations"].get(origin)
            if forward and units > (forward.get("applied") or 0):
                yield f"{units} go back for {origin[:8]}, which took {forward.get('applied')}"


def confirmed(f):
    """I6. What a caller had confirmed before the fault is there and says the same."""
    stored = {r["id"]: r for r in f["requests"]}
    for c in f["clients"]:
        r = stored.get(c["id"])
        if not r:
            yield f"{c['id']}, confirmed for key {c['key']}, is gone"
            continue
        if r["input"] != c["input"]:
            yield f"{c['id']} was confirmed with another input"
        if c.get("status") in ENDED and (r["status"], r["result"]) != (c["status"], c.get("result")):
            yield f"{c['id']} was seen {c['status']} and is {r['status']} now, or has another result"


def permitted(f, tolerance=0):
    """I7. Each call that left had an approval and a permit of its own before, and left once."""
    known = {key: op for _, key, op, _ in operations(f)}
    for target, book in f["targets"].items():
        calls = Counter((a["key"], a["attempt"]) for a in book["arrival"] if a["op"] == "execute")
        for (key, attempt), count in calls.items():
            if count > 1:
                yield f"{target} got attempt {attempt} of {key[:8]} {count} times"
        for a in book["arrival"]:
            if a["op"] != "execute":
                continue
            what = f"{target} got {a['action']} {a['key'][:8]} attempt {a['attempt']}"
            history = ((known.get(a["key"]) or {}).get("review") or {}).get("history")
            if not history:
                yield f"{what}, which was never planned"
                continue
            step = {}
            for entry in history:
                kind = entry["kind"]
                if kind in ("approved", "revoked", "rejected", "approval_void"):
                    step["may"] = kind == "approved"
                elif kind == "granted" and entry["detail"]["attempt"] == a["attempt"]:
                    step["granted"] = step.get("may", False)
                elif kind == "consumed" and entry["detail"]["attempt"] == a["attempt"]:
                    step["consumed"] = step.get("granted") and entry["at"] <= a["at"] + tolerance
            if not step.get("granted"):
                yield f"{what} without an approved permit"
            elif not step.get("consumed"):
                yield f"{what} before its permit was used"


def continuous(f):
    """I8. The places of the events are 1..n, and a subscriber from the beginning gets just them."""
    kept = defaultdict(list)
    reduced = {a["scope"] for a in f["archives"] if a["body"].get("compacted")}
    for e in f["events"]:
        kept[e["scope"]].append(e)
        if (e["said_cursor"], e["said_revision"]) != (e["cursor"], e["revision"]):
            yield f"event {e['cursor']} says {e['said_cursor']}"
        if e["kept_status"] != e["status"]:
            yield f"event {e['cursor']} says {e['status']}, its checkpoint {e['kept_status']}"
    for scope in f["scopes"]:
        cursors = [e["cursor"] for e in kept[scope["scope"]]]
        if scope["scope"] not in reduced and cursors != list(range(1, scope["cursor"] + 1)):
            missing = sorted(set(range(1, scope["cursor"] + 1)) - set(cursors))[:5]
            yield f"{len(cursors)} events up to {scope['cursor']}, missing {missing}"
    for scope, items in f["feeds"].items():
        # The type has a public name of its own, and `seq` counts within the request.
        want = [(e["revision"], e["id"], e["revision"], e["status"], e["at"]) for e in kept[scope]]
        got = [(i["seq"], i["request_id"], i["revision"], i["status"], i["time_ms"]) for i in items]
        if got != want:
            lost = [w for w in want if w not in got][:3]
            twice = [g for g, n in Counter(got).items() if n > 1][:3]
            yield f"the subscriber got {len(got)} of {len(want)} events, lost {lost}, twice {twice}"


def readable(f):
    """I9. Every object that is named is there with its digest, and an archive alone gives the result."""
    if "bytes" not in f:
        return
    where = {(o["scope"], o["digest"]): f"{o['scope']}/{o['physical']}" for o in f["objects"] if o["state"] == "pinned"}
    for (_, digest), path in where.items():
        raw = f["bytes"][path]
        if raw is None or hashlib.sha256(raw).hexdigest() != digest:
            yield f"object {digest[:12]} is {'gone' if raw is None else 'damaged'}"
    requests = {(r["scope"], r["id"]): r for r in f["requests"]}
    for r in f["requests"]:
        for item in r["files"] or []:
            digest = (item.get("reference") or {}).get("sha256")
            if digest and (r["scope"], digest) not in where:
                yield f"{r['id']} names file {digest[:12]}, which is not kept"
    for a in f["archives"]:
        parts = a["body"].get("segments") or [a["body"]]
        paths = [where.get((a["scope"], p["sha256"])) for p in parts]
        raw = b"".join(f["bytes"].get(p) or b"" for p in paths)
        if None in paths or hashlib.sha256(raw).hexdigest() != a["body"]["sha256"]:
            yield f"the archive of {a['id']} is not complete"
            continue
        with contextlib.suppress(ValueError):
            document = json.loads(raw)
            last, r = document["events"][-1]["checkpoint"], requests.get((a["scope"], a["id"]))
            if r and (last["status"], last.get("result")) != (r["status"], r["result"]):
                yield f"the archive of {a['id']} ends with another result"
            line = timelines_of(f, a)
            if line and [e["revision"] for e in document["events"]] != [
                e["revision"] for e in line if e["revision"] <= a["body"]["revision"]
            ]:
                yield f"the archive of {a['id']} has other events"
            continue
        yield f"the archive of {a['id']} cannot be read"


def apart(f):
    """I10. With the right of one tenant nothing of another one can be read."""
    for v in f["visits"]:
        if v["by"] != v["of"] and v["answer"] is not None:
            yield f"{v['by']} read {v['method']} of {v['of']}: {str(v['answer'])[:80]}"
    if f["visits"] and not any(v["by"] == v["of"] and v["answer"] is not None for v in f["visits"]):
        yield "nobody could read even his own data, so the visits prove nothing"


def owned(f):
    """I11. What is still open names its reason, who has to act and what he can do."""
    for r in f["requests"]:
        if r["status"] in ENDED + ("queued", "running"):
            continue
        # Somebody known has the next move: a person, a child, an agent, or who takes back its writes.
        waits = {
            "waiting_interaction": (r["interaction"] or {}).get("interaction_id"),
            "waiting_child": r["child"] or r["children"],
            "waiting_agent": r["round"],
        }
        if r["status"] in waits:
            if not waits[r["status"]]:
                yield f"{r['id']} is {r['status']} and nothing says for what"
            continue
        if r["status"] == "cancelling" and r["undo"]:
            continue
        reason = (r["error"] or {}).get("code") or r["pending"]
        if r["saga"]:
            step = r["next"] or {}
            if not (step.get("op") and step.get("reason") and step.get("owner")):
                yield f"{r['id']} is {r['status']} and names no next step: {step}"
        elif not reason:
            yield f"{r['id']} is {r['status']} without a reason"
    for rid, answer in f["handling"].items():
        said = answer.get("handling") or {}
        if not (said.get("code") and said.get("responsible") and said.get("actions")):
            yield f"{rid} is {answer['status']} and tells nobody what to do: {said}"


CHECKS = {
    "I1": one_request_per_key,
    "I2": one_end,
    "I3": one_owner,
    "I4": one_effect,
    "I5": balances,
    "I6": confirmed,
    "I7": permitted,
    "I8": continuous,
    "I9": readable,
    "I10": apart,
    "I11": owned,
}


def violations(facts, *names):
    found = {name: list(CHECKS[name](facts)) for name in names or CHECKS}
    return {name: seen for name, seen in found.items() if seen}


def counted(facts):
    """How much the scan looked at. A scan of nothing is no proof."""
    calls = [a for book in facts["targets"].values() for a in book["arrival"]]
    return {
        **{k: len(facts[k]) for k in ("scopes", "submissions", "requests", "events", "archives", "clients")},
        "operations": sum(len(b["operations"]) for b in facts["ledger"].values()),
        "postings": sum(len(b["postings"]) for b in facts["targets"].values()),
        "calls": len(calls),
        "objects": len(facts.get("bytes", {})),
        "feed": sum(map(len, facts["feeds"].values())),
        "visits": len(facts["visits"]),
        "open": sum(r["status"] not in ENDED for r in facts["requests"]),
    }


def follow(pool, get):
    """The whole feed of a deployment, read page by page from the beginning by a new subscriber."""
    items, cursor = [], 0
    while True:
        query = urllib.parse.urlencode({**pool.scope, "cursor": cursor, "wait": 0})
        page = get(f"{pool.url}/service/feed?{query}", pool.tokens["admin"])
        items += page["items"]
        if not page["items"]:
            return items
        cursor = page["next_cursor"]


def visit(tenants):
    """What each tenant gets from every request, its own and those of the others.

    tenants  {name: (ask, [request ids])} with ask(method, request) -> answer, or None when refused
    """
    methods = ("get", "events", "archive", "diagnostics")
    return [
        {"by": name, "of": other, "method": method, "answer": ask(method, rid)}
        for name, (ask, _) in tenants.items()
        for other, (_, ids) in tenants.items()
        for rid in ids
        for method in methods
    ]


def record(facts):
    """The facts without the contents of files, for the evidence of a run."""
    kept = {k: v for k, v in facts.items() if k not in ("bytes", "lines", "ledger")}
    kept["bytes"] = {k: v and base64.b16encode(hashlib.sha256(v).digest()).decode() for k, v in facts.get("bytes", {}).items()}
    return kept


def sweep(container, root, store, out=None):
    """Scans a deployment that has stopped: its database, the targets in `root` and its objects."""
    targets = {p.parent.name: p for p in Path(root).glob("*/target.db")}
    facts = load(psql(container), targets=targets, store=store)
    found = violations(facts)
    report = {"looked_at": counted(facts), "violations": found}
    print("invariants:", json.dumps(report, ensure_ascii=False)[:2000], flush=True)
    if out:
        name = f"{Path(root).name}-{hashlib.sha256(container.encode()).hexdigest()[:8]}.json"
        with contextlib.suppress(FileExistsError):
            Path(out).mkdir(parents=True)
        (Path(out) / name).write_text(json.dumps(report | {"facts": record(facts) if found else None}, indent=1))
    return found
