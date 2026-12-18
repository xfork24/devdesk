"""Read-only observations from the actual handed-over project and original analyst."""

from history import entity, read, workbook
from upgrade import sha, write


def repeat(client, job, target, verified, folder, book):
    saved = verified["repeat"]
    ref = saved["receipt"]["reference"]
    assert ref["project_id"] == target["project_id"]
    assert len(saved["receipt"]["starts"]) == 1
    assert (
        ref["sha256"] == sha(folder / "repeat/rendered.xlsx") != book["data"]["sha256"]
    )
    records = client.call(
        "query.domain.entities",
        project_id=target["project_id"],
        epoch=target["domain_epoch"],
        types=[book["type_ref"]],
    )["records"]
    (previous,) = [r for r in records if r["data"]["output"] == ref]
    second = workbook(client, job, previous["id"])
    assert second["data"]["sha256"] == ref["sha256"]
    original, successor = book["origin"], second["origin"]
    assert original["root_id"] != successor["root_id"]
    execution = client.call(
        "query.domain.workflow",
        project_id=target["project_id"],
        epoch=target["domain_epoch"],
        execution_id=successor["root_id"],
    )["runtime"]
    assert (
        execution["status"] == "completed"
        and execution["owner_id"] == successor["owner_id"]
    )
    assert execution["workflow_ref"] == job["first"]["workflow_ref"]
    assert execution["plan"]["standard_ref"] == job["first"]["standard_ref"]
    batch = entity(client, target, successor["owner_id"])
    assert [f["sha256"] for f in batch["data"]["materials"]] == [
        sha(folder / "repeat" / f) for f in ("工程量.xlsx", "人工.xlsx")
    ]
    assert batch["data"]["day"] != job["first"]["audit"]["day"]
    return {"workbook": second, "batch": batch, "inputs": batch["data"]["materials"]}


def discussion(client, scope, job, verified, prior, out):
    request = read(prior / "command.json")
    reply = read(prior / "response.json")
    assert reply["category"] == request["category"] == "method"
    assert (
        reply["source_project"] == scope["project_id"]
        and request["project_id"] == job["project"]
    )
    assert reply["state"] == "discussion"
    book = workbook(client, job, request["workbook_id"])
    assert book["data"]["sha256"] == request["sha256"]
    session = client.call("query.session", **scope, id=reply["session_id"], limit=100)
    assert session["session"]["project_id"] == scope["project_id"]
    binding = session["session"]["runtime_binding"]["agent_configuration"]
    origins = [x for x in verified["actors"] if x["step"] == "interview"]
    assert origins
    for actor in origins:
        assert actor["agent"] == binding["agent_revision_id"]
        assert actor["model"] == binding["model_revision_id"]
        assert actor["harness"] == binding["harness_revision_id"]
    (turn,) = [r for r in session["turns"] if r["id"] == reply["turn_id"]]
    for value in [
        request["description"],
        book["id"],
        job["root"],
        job["release_id"],
        request["sha256"],
    ]:
        assert value in turn["input"]
    responses = [
        e["content"]
        for e in session["events"]
        if e["kind"] == "assistant"
        and e["content"].strip()
        and (
            e.get("turn_id") == turn["id"]
            or (not e.get("turn_id") and len(session["turns"]) == 1)
        )
    ]
    out.mkdir(mode=0o700)
    evidence = {
        "session": reply["session_id"],
        "turn": turn["id"],
        "state": turn["status"],
        "responses": responses,
        "workbook": book["id"],
        "original_actors": origins,
        "release": job["release_id"],
        "scope": "discussion only",
    }
    write(out / "assessment.json", evidence)
    if turn["status"] == "completed":
        assert responses, "No feedback assessment traceable to the exact turn"
    print(
        "Original analyst discussion",
        turn["status"],
        len(responses),
        "assistant events",
    )


def submit(client, token, scope, job, args, out):
    """Open only the exact linked synthetic rule draft, with its own public example."""
    import os
    import subprocess
    from pathlib import Path

    draft = read(args.draft / "draft.json")
    previous = read(args.draft / "response.json")
    assert previous["state"] == "draft" and previous["category"] == "rule"
    assert previous["source_project"] == scope["project_id"]
    assert (
        previous["matter"] == draft["id"]
        and entity(client, scope, draft["id"]) == draft
    )
    assert not draft["data"]["destination"]
    import json

    origin = json.loads(draft["data"]["previous"])
    assert (
        origin["workbook"] == args.workbook
        and origin["release_id"] == job["release_id"]
    )
    assert origin["root"] == job["root"] and origin["project"] == job["project"]
    assert workbook(client, job, args.workbook)["data"]["sha256"] == origin["sha256"]
    public = args.samples.resolve()
    assert public.name == "public"
    manifest = read(public.parent.parent / "observed.json")["files"]
    names = ["工程量.xlsx", "人工.xlsx", "试点模板.xlsx", "预期日报.xlsx"]
    digests = {name: manifest["samples/public/" + name] for name in names}
    for name in names:
        assert sha(public / name) == digests[name]
    assert (
        client.call("query.domain.active", domain_id=job["candidate"]["domain"])[
            "active"
        ]["digest"]
        == job["installed_digest"]
    )
    out.mkdir(mode=0o700)
    write(
        out / "submission.json",
        {
            "scope": scope,
            "draft": draft,
            "public": str(public),
            "documents": digests,
            "day": read(public / "expected.json")["day"],
        },
    )
    subprocess.run(
        ["node", Path(__file__).with_name("history_revision.mjs"), client.origin, out],
        env={
            "PATH": os.environ["PATH"],
            "HOME": str(Path.home()),
            "DEVDESK_VERIFY_ACCESS_TOKEN": token,
        },
        check=True,
        timeout=210,
    )
    successor = read(out / "case.json")
    assert successor["root"] != job["root"] and successor["owner"] == draft["id"]
    assert entity(client, scope, draft["id"])["data"] == successor["data"]
    print("Rule revision submitted", successor["root"])
