"""AK-10: what a cluster recorded is decided once more by `preflight --replay`.

The Host gets one file and an empty environment, after the database, the object store and every
process of the scene are gone. Runs also on the histories that runtime_parity.py leaves.
"""

import base64
import json
import subprocess
import uuid

from domain_runtime import until
from runtime_pool import stop
from runtime_retention import WINDOW, gone, policy
from runtime_saga import pool_sql
from runtime_scenes import main, scene
from runtime_semantics import stateful

EVENTS = "SELECT coalesce(jsonb_agg({} ORDER BY revision),'[]') FROM {} WHERE request_id='{}'"


def history(pool, rid):
    """Every event with the whole request after it."""
    whole = EVENTS.format("jsonb_build_array(event,checkpoint)", "runtime_history", rid)
    return json.loads(pool_sql(pool, whole))


def stored(pool, rid):
    """The rows as they are stored: most checkpoints are only a change."""
    return json.loads(pool_sql(pool, EVENTS.format("to_jsonb(e)", "runtime_events e", rid)))


def archived(pool, rid):
    """The answers of `service.archive`, one for each segment."""

    def ready():
        entry = pool.rpc("archive", "admin", request_id=rid)
        return entry if entry.get("sha256") else None

    entry = until(ready)
    parts = range(len(entry.get("segments", [])))
    return [pool.rpc("archive", "admin", request_id=rid, segment=n) for n in parts] or [entry]


def write(out, name, value):
    (out / f"{name}.json").write_text(json.dumps(value, ensure_ascii=False))


def file(pool, name, rid):
    """Leaves the history of a request as rows, as the answers of the archive and as a document."""
    answers = archived(pool, rid)
    document = b"".join(base64.b64decode(part["content_base64"]) for part in answers)
    write(pool.out, f"history-{name}-rows", stored(pool, rid))
    write(pool.out, f"history-{name}-answers", answers)
    write(pool.out, f"history-{name}-document", json.loads(document))


def offline(host, path, *flags):
    """The report and the error of one replay. No configuration, service or program is in reach."""
    done = subprocess.run(
        [host.resolve(), "--role", "preflight", "--replay", path.resolve(), *flags],
        capture_output=True,
        text=True,
        check=False,
        cwd=path.parent,
        env={"PATH": "/nonexistent"},
    )
    report = json.loads(done.stdout) if done.stdout.strip() else None
    assert (done.returncode == 0) == (report is not None and not done.stderr.strip()), done
    return report, done.stderr


def again(args, names):
    """Every step of these histories comes out as it was recorded, in each of the three forms."""
    out = args.out.resolve()
    for name in names:
        forms = ("rows", "answers", "document")
        reports = [offline(args.host, out / f"history-{name}-{form}.json") for form in forms]
        rows = json.loads((out / f"history-{name}-rows.json").read_text())
        for (report, error), form in zip(reports, forms, strict=True):
            assert report and report["result"] == "equal", (name, form, error, report)
        whole = reports[0][0]
        assert whole["events"] == len(rows) and whole["decided"] > 0, whole
        assert whole["decided"] + whole["told"] == len(rows), whole
        write(out, f"replay-{name}", whole)
        print(f"{name}: {whole['decided']} of {len(rows)} events decided again, all equal")


def removed(args):
    """After the retention removed a request, its signed archive is what is left of it."""
    with scene(args, change=stateful) as pool:
        pool.cfg["retention"] = policy(finished_ms=20 * WINDOW)
        pool.start("control")
        pool.start("runtime")
        rid = pool.submit("steps 40")
        assert pool.settled(rid)["status"] == "completed"
        write(pool.out, "history-removed-rows", stored(pool, rid))
        gone(pool, rid, seconds=120)
        answers = archived(pool, rid)
        write(pool.out, "history-removed-answers", answers)
        key = json.loads(answers[0]["compacted"]["statement"])["key"]
    path = args.out.resolve() / "history-removed-answers.json"
    report, error = offline(args.host, path, "--public-key", key)
    assert report["result"] == "equal" and report["trusted"], (error, report)
    assert report["signed_by"] == key, report
    _, error = offline(args.host, path, "--public-key", base64.b64encode(bytes(32)).decode())
    assert "untrusted_key" in error, error
    answers[0]["content_base64"] = base64.b64encode(b'{"events":[]}').decode()
    write(args.out, "history-forged-answers", answers)
    _, error = offline(args.host, args.out / "history-forged-answers.json", "--public-key", key)
    assert "archive_differs" in error, error


SWAP = """UPDATE runtime_record SET body=jsonb_set(body,'{{continuation,interpreter}}','"{}"')
 WHERE kind='request' AND key='{}'"""


def stopped(args):
    """A request of another interpreter stops and is kept. Offline it is refused as well."""
    with scene(args, change=stateful) as pool:
        pool.start("control")
        runtime = pool.start("runtime")
        rid = pool.submit("ask card", interaction_mode="interactive")
        pool.wait(rid, "waiting_interaction")
        stop(runtime)
        interpreter = pool.row(rid)["continuation"]["interpreter"]
        pool.edit(SWAP.format("future", rid))
        q = pool.rpc("get", request_id=rid)["interaction"]
        about = {"interaction_id": q["interaction_id"], "revision": q["revision"]}
        said = {"action": "confirm", "answer": {}, "command_id": uuid.uuid4().hex}
        pool.rpc("respond", "reviewer", request_id=rid, **about, **said)
        before = pool.row(rid)
        pool.start("runtime")
        held = pool.settled(rid)
        assert held["status"] == "blocked", held
        error = held["error"]
        assert error["code"] == "execution_denied", held
        assert error["reason"] == "incompatible_checkpoint", held
        after = pool.row(rid)
        for kept in ("continuation", "state", "receipt", "input", "digest", "step"):
            assert after[kept] == before[kept], kept
        assert pool_sql(pool, "SELECT count(*) FROM runtime_record WHERE kind='entity'") == "0"
        path = pool.out / "history-stopped-rows.json"
        write(pool.out, "history-stopped-rows", stored(pool, rid))
        _, error = offline(args.host, path)
        assert "incompatible_checkpoint" in error, error
        # Hosts that know the interpreter take the request up again.
        pool.edit(SWAP.format(interpreter, rid))
        about = {"request_id": rid, "revision": pool.row(rid)["revision"]}
        why = {"action": "resume", "reason": "解释器已恢复", "command_id": uuid.uuid4().hex}
        pool.rpc("resolve", "admin", **about, **why)
        assert pool.settled(rid)["status"] == "completed"


CASES = {"removed": removed, "stopped": stopped}

if __name__ == "__main__":
    main(__doc__, CASES)
