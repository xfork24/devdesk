"""Audit the isolated multi-Task engineering trial against actual Git and Host receipts."""

import argparse
import base64
import hashlib
import io
import json
import os
import re
import sqlite3
import subprocess
import tempfile
from pathlib import Path
from uuid import uuid4
from zipfile import ZipFile

import engineering_trial as trial
from engineering_approval import context
from engineering_evidence import value_digest
from export_evidence import feature_database, read_payload, record_reader
from verify_project_regression import check_frozen_test, check_merge, read_output


def audit_agent_reads(out, project, tree):
    """Check actual candidate evidence reads, including chunked replies."""
    database = project / "project.sqlite3"
    assert database.resolve().is_relative_to(out.resolve())
    evidence = []
    owner = next(iter(tree.values()))["runtime"]["owner_id"]
    with (
        sqlite3.connect(database.as_uri() + "?mode=ro", uri=True) as db,
        feature_database(db, project, owner) as records,
    ):
        read = record_reader(records, project, owner)
        by_agent = {}
        for (call,) in records.execute(
            "SELECT id FROM governance_records WHERE type='platform_call' ORDER BY created_at"
        ):
            row = read("platform_call", call)
            if (
                row.get("handler") != "workflow.outputs.read"
                or row["status"] != "succeeded"
            ):
                continue
            caller = row["request"]["caller"]
            key = (caller.get("session_id"), caller.get("execution_id"))
            by_agent.setdefault(key, []).append((call, row))
        for key, view in tree.items():
            (review,) = [
                s
                for s in view["runtime"]["steps"]
                if "candidate_test_evidence" in (s.get("runtime_context") or {})
            ]
            index = review["runtime_context"]["candidate_test_evidence"]
            prefix = "candidate-test-receipt:" + review["id"] + ":"
            expected = {prefix + "index": value_digest(index)}
            for task in (
                index["children"] if "children" in index else [index["current"]]
            ):
                for color in ("red", "green"):
                    expected[task[color]["id"]] = task[color]["value_digest"]
            fragments = {}
            for call, row in by_agent[(review["session_id"], review["id"])]:
                assert row["request"]["instance_id"] == key
                reply = read_payload(db, records, project, row["receipt"])
                assert row["receipt_digest"] == value_digest(reply)
                for chunk in reply["outputs"]:
                    if not chunk["id"].startswith(prefix):
                        continue
                    assert chunk["value_digest"] == expected[chunk["id"]]
                    fragments.setdefault(chunk["id"], {})[chunk["offset"]] = (
                        call,
                        chunk,
                    )
            for proof, digest in expected.items():
                body = bytearray()
                calls = []
                while True:
                    call, chunk = fragments[proof][len(body)]
                    calls.append(call)
                    assert chunk["value_chunk"]
                    body.extend(chunk["value_chunk"].encode())
                    if chunk["next_offset"] is None:
                        break
                    assert chunk["next_offset"] == len(body)
                assert len(body) == chunk["total_bytes"]
                assert hashlib.sha256(body).hexdigest() == digest
                evidence.append(
                    {
                        "instance": key,
                        "session": review["session_id"],
                        "proof": proof,
                        "digest": digest,
                        "calls": calls,
                    }
                )
    trial.write(out / "actual-advisory-reads.json", evidence)
    print("Verified actual Agent evidence reads", len(evidence))


def trace_rework(client, identity, view):
    """Preserve prior rounds and their plan decisions separately from model retries."""
    records = []
    seen = set()
    page = view
    while True:
        for row in page["history"]:
            assert row["id"] not in seen
            seen.add(row["id"])
            if row["type"] in ("workflow_execution_history", "workflow_plan_revision"):
                records.append(row)
        if not page["history_more"]:
            break
        assert page["next_history_before"] is not None
        page = client.rpc(
            "query.workflow_instance",
            {
                "id": identity,
                "view": "detail",
                "history_before": page["next_history_before"],
            },
        )
    reworked = [
        {
            "step": step["step"],
            "execution": step["id"],
            "round": step["round"],
            "previous_execution": step["rework"]["previous_execution_id"],
            "reason": step["rework"]["reason"],
        }
        for step in view["runtime"]["steps"]
        if step.get("rework")
    ]
    return {"current_rework": reworked, "history": records}


def collect_agents(client, out, tree, *, recovery_driver=None):
    """Use the actual bound sessions, including the Agent who dispatched the Feature."""
    root = next(iter(tree))
    config = trial.load(out / "saved.json")["data"]
    fixed = out.name.startswith("p5-j2-fixed-")
    assert config["orchestration"]["mode"] == ("rust" if fixed else "agent_auto")
    actors = []

    def record(role, agent, session, operation, turn=None):
        q = client.rpc("query.session", {"id": session, "limit": 3})
        binding = q["current_runtime_binding"]["agent_configuration"]
        assert (
            binding["agent_revision_id"] == config["role_agent_bindings"][role] == agent
        )
        key = role.split("role-")[-1].split(":")[0]
        major = key in ("team-manager", "analyst", "architect")
        assert binding["model_revision_id"] == (
            "builtin-model-gpt-6-2-sol-high:1"
            if major
            else "builtin-model-glm-5-3-flash:1"
        )
        if major:
            assert binding["harness_revision_id"] == "builtin-harness-codex-managed:2"
        if turn:
            assert any(
                row["id"] == turn and row["status"] == "completed" for row in q["turns"]
            )
        actors.append(
            {
                "role": role,
                "operation": operation,
                "session": session,
                "turn": turn,
                "agent": agent,
                "model": binding["model_revision_id"],
                "harness": binding["harness_revision_id"],
            }
        )

    if not fixed or recovery_driver is not None:
        manager = client.rpc("query.orchestration", {"root_instance_id": root})
        controller = manager["record"]["data"]
        if fixed:
            assert recovery_driver["mode"] == "agent"
            assert manager["record"]["id"] == recovery_driver["controller_id"]
            assert recovery_driver["origin"]["kind"] == "driver"
            assert recovery_driver["recovery_execution_id"]
        record(
            controller["role_ref"],
            controller["agent_revision_id"],
            controller["session_id"],
            "manager",
        )
    dispatch = {}
    phase_reviews = {}
    revision_history = {}
    signatures = []
    for identity, view in tree.items():
        run = view["runtime"]
        assert run["plan"]["standard_ref"] == config["standard_ref"]
        expected = (
            config["workflow_ref"]
            if identity == root
            else "software-development.workflow-task-development:17"
        )
        assert run["workflow_ref"] == expected
        document = run["plan"]["document"]
        phases = [
            s["key"] for s in document["stages"] if s.get("dispatch", {}).get("reviews")
        ]
        assert len(phases) == (4 if identity == root else 2)
        dispatch[identity] = phases
        nodes = {s["key"]: s for s in document["steps"]}
        runs = {s["step"]: s for s in run["steps"]}
        revision_history[identity] = trace_rework(client, identity, view)
        phase_reviews[identity] = {}
        for stage in document["stages"]:
            if stage["key"] not in phases:
                continue
            policy = stage["dispatch"]
            primary = runs[policy["primary"]]
            assert primary["status"] == "completed"
            evidence = []
            for name in policy["reviews"]:
                reviewer = runs[name]
                assert nodes[name]["executor"]["type"] == "agent"
                assert reviewer["status"] == "completed" and reviewer["outputs"]
                assert reviewer["session_id"] and reviewer["turn_id"]
                assert reviewer["agent_revision_id"] != primary.get("agent_revision_id")
                assert reviewer["session_id"] != primary.get("session_id")
                evidence.append(
                    {
                        "review": name,
                        "primary_execution": primary["id"],
                        "review_execution": reviewer["id"],
                        "session": reviewer["session_id"],
                        "turn": reviewer["turn_id"],
                        "outputs": reviewer["outputs"],
                    }
                )
            phase_reviews[identity][stage["key"]] = evidence
        for step in run["steps"]:
            node = nodes[step["step"]]
            if step["status"] != "completed":
                continue
            if node.get("confirmation") == "human":
                signatures.append(step["step"])
            if node["executor"]["type"] == "agent":
                record(
                    node["executor"]["role_ref"],
                    step["agent_revision_id"],
                    step["session_id"],
                    step["step"],
                    step["turn_id"],
                )
    data = {
        "actors": actors,
        "phases": dispatch,
        "signed_gates": signatures,
        "phase_reviews": phase_reviews,
        "revision_history": revision_history,
        "recovery_driver": recovery_driver,
    }
    trial.write(out / "agent-evidence.json", data)
    print(
        "Verified runtime bindings",
        len(actors),
        len({a["harness"] for a in actors}),
        signatures,
    )
    return data


def run_tests(out, repository, revision, image, *, modules=2):
    """Exercise official tests outside the independent Red/Green and frozen project recipe."""
    if not re.fullmatch(r"sha256:[0-9a-f]{64}", image) or not re.fullmatch(
        r"[0-9a-f]{40}", revision
    ):
        raise ValueError("Pin the original image and revision")
    files = subprocess.check_output(
        ["git", "-C", repository, "ls-tree", "-r", "--name-only", revision, "tests/"],
        text=True,
    ).splitlines()
    files = [
        name
        for name in files
        if re.fullmatch(r"tests/[a-zA-Z0-9_.-]+\.(?:mjs|js|cjs)", name)
    ]
    assert len(files) == 2 + modules, files
    with tempfile.TemporaryDirectory(dir=out) as scratch:
        archive = subprocess.check_output(
            ["git", "-C", repository, "archive", revision]
        )
        subprocess.run(["tar", "-C", scratch, "-xf", "-"], input=archive, check=True)
        command = [
            "docker",
            "run",
            "--pull",
            "never",
            "--rm",
            "--network",
            "none",
            "--read-only",
            "--cap-drop",
            "ALL",
            "--security-opt",
            "no-new-privileges",
            "--memory",
            "512m",
            "--pids-limit",
            "120",
            "-v",
            str(Path(scratch).resolve()) + ":/work:ro",
            "-w",
            "/work",
            "--entrypoint",
            "node",
            image,
            "--test",
            *files,
        ]
        done = subprocess.run(
            command, capture_output=True, text=True, timeout=90, check=False
        )
    result = {
        "revision": revision,
        "image": image,
        "files": files,
        "command": command[-len(files) - 2 :],
        "stdout": done.stdout,
        "stderr": done.stderr,
        "exit_code": done.returncode,
    }
    trial.write(out / ("official-tests-" + revision + ".json"), result)
    counts = {
        name: int(value)
        for name, value in re.findall(
            r"^(?:# |ℹ )?(tests|pass|fail|cancelled|skipped|todo) (\d+)\s*$",
            done.stdout,
            re.MULTILINE,
        )
    }
    assert done.returncode == 0, done.stderr[:320]
    assert counts["tests"] == counts["pass"] >= len(files), counts
    assert not any(counts[key] for key in ("fail", "cancelled", "skipped", "todo")), (
        counts
    )
    return result


def verify_registration(original, current):
    before, after = original.splitlines(), current.splitlines()
    # In one trial the editor inserted the final newline before }); instead
    # of after it. Preserve and check every original line, including blanks.
    if (
        len(after) == len(before) + 4
        and after[-2] == ""
        and not current.endswith("\n")
        and original.endswith("\n")
    ):
        del after[-2]
    assert len(after) == len(before) + 3
    assert re.fullmatch(
        r"""import\s+(?:\{\s*test\s*\}|test)\s+from\s*["']node:test["'];?""",
        after[0],
    )
    assert after[-1] in ("});", "})")
    pos = next((i for i, s in enumerate(after) if s.startswith("test(")), None)
    assert pos and all(line.startswith("import ") for line in after[1:pos])
    assert re.fullmatch(r"""test\(["'][^'"]+["'],\s*\(\)\s*=>\s*\{""", after[pos])
    assert after[1:pos] + after[pos + 1 : -1] == before


def check_baseline_registration(out, repository, revision):
    """The only permitted baseline maintenance is registering the original assertions."""
    baseline = trial.load(out / "discovery.json")["revision"]

    def source(commit, filename):
        return subprocess.check_output(
            ["git", "-C", repository, "show", commit + ":" + filename], text=True
        )

    records = []
    for name in ("tests/contract.test.mjs", "tests/report.test.mjs"):
        original = source(baseline, name)
        current = source(revision, name)
        if original == current:
            continue
        assert (out / "registration-fix.json").exists()
        verify_registration(original, current)
        records.append(
            {
                "path": name,
                "before": hashlib.sha256(original.encode()).hexdigest(),
                "after": hashlib.sha256(current.encode()).hexdigest(),
            }
        )
    if records:
        trial.write(
            out / ("registration-" + revision + ".json"),
            {"base": baseline, "revision": revision, "checks": records},
        )


def audit_instance(
    client, out, repository, identity, view, root, *, preview=False, repair_base=None
):
    runtime = view["runtime"]
    print("Checking", identity, runtime["status"], flush=True)
    assert runtime["root_instance_id"] == root
    steps = {step["step"]: step for step in runtime["steps"]}
    if preview:
        assert (
            identity == root and steps["approval"]["status"] == "waiting_confirmation"
        )
        assert steps["merge"]["status"] == "queued"
    else:
        assert runtime["status"] == "completed"
        assert all(step["status"] == "completed" for step in steps.values())
    results = {}
    for name in (
        "source_publish",
        "regression",
        "publication",
        "merge_regression",
        "merge",
        "red",
        "green",
    ):
        if name not in steps or (preview and name == "merge"):
            continue
        step = steps[name]
        value = read_output(client, identity, step["outputs"]["result"])
        assert (
            value["execution_id"] == step["id"]
            and value["input_digest"] == step["input_digest"]
        )
        assert value["provenance"]["kind"] == "platform"
        results[name] = value["value"]
    trial.write(out / (identity + "-outputs.json"), results)
    publication = results["publication"]
    source, candidate = publication["source_revision"], publication["revision"]
    assert results["source_publish"]["revision"] == source
    if not preview:
        check_merge(results["merge"], publication)
    for name, revision in (("regression", source), ("merge_regression", candidate)):
        check_frozen_test(repository, results[name], revision)
        check_baseline_registration(out, repository, revision)
    assert results["regression"]["recipe"] == results["merge_regression"]["recipe"]
    assert (
        results["regression"]["operation_id"]
        != results["merge_regression"]["operation_id"]
    )
    advisory = next(
        step["runtime_context"]["candidate_test_evidence"]
        for step in steps.values()
        if "candidate_test_evidence" in (step.get("runtime_context") or {})
    )
    assert advisory["candidate_revision"] == candidate
    assert advisory["source_revision"] == source
    assert advisory["publication_receipt_id"] == steps["publication"]["tool_call_id"]
    assert (
        advisory["candidate_regression_receipt_id"]
        == steps["merge_regression"]["tool_call_id"]
    )
    if identity != root:
        current = advisory["current"]
        assert "children" not in advisory
        assert current["instance_id"] == identity
        assert current["owner_id"] == runtime["owner_id"]
        assert current["same_recipe"] and current["same_frozen_recipe_source"]
        assert current["green_matches_source"]
        for key in ("red", "green"):
            assert current[key]["receipt_id"] == steps[key]["tool_call_id"]
            assert current[key]["execution_id"] == steps[key]["id"]
            assert current[key]["value_digest"] == value_digest(results[key])
            assert current[key]["candidate"] == results[key]["candidate"]
        red, green = results["red"], results["green"]
        check_frozen_test(repository, red, red["candidate"], red=True)
        check_frozen_test(repository, green, source)
        assert red["execution"]["files"] == green["execution"]["files"]
        assert (
            red["recipe"] == green["recipe"]
            and red["container_id"] != green["container_id"]
        )
    else:
        assert "current" not in advisory
        assert len(advisory["children"]) == (1 if repair_base else 2)
        for member in advisory["children"]:
            assert member["green_matches_child_source"]
            assert member["merged_revision_in_parent_source"]
            assert member["candidate_matches_merged_changes"]
            assert member["same_recipe"] and member["same_frozen_recipe_source"]
    pr = publication["pull_request"]
    remote = trial.load(out / "pulls.json")["pulls"][pr["number"] - 1]
    if preview:
        assert not remote["merged"] and candidate in (
            remote["head"]["sha"],
            remote["merge_commit_sha"],
        )
    else:
        assert remote["merged"] and remote["merge_commit_sha"] == candidate
    assert (
        remote["head"]["sha"] == pr["head"]
        and remote["base"]["ref"] == pr["base_branch"]
    )
    assert pr["repository"] == trial.REPO
    actual = subprocess.check_output(
        [
            "git",
            "-C",
            out / "loopback/trial.git",
            "show",
            "-s",
            "--format=%T %P",
            candidate,
        ],
        text=True,
    ).split()
    assert actual[:2] == [publication["tree"], publication["target_revision"]]
    modules = 2 if identity == root else 1
    if repair_base:
        assert out.name == "p5-j2-fixed-2026121401"
        assert re.fullmatch(r"[0-9a-f]{40}", repair_base)
        for revision in (source, candidate):
            subprocess.run(
                [
                    "git",
                    "-C",
                    repository,
                    "merge-base",
                    "--is-ancestor",
                    repair_base,
                    revision,
                ],
                check=True,
            )
            changes = subprocess.check_output(
                [
                    "git",
                    "-C",
                    repository,
                    "diff",
                    "--name-status",
                    repair_base,
                    revision,
                ],
                text=True,
            ).splitlines()
            assert "M\truntime/worker.mjs" in changes
            assert (
                len(
                    [
                        c
                        for c in changes
                        if re.fullmatch(r"A\ttests/[a-zA-Z0-9_.-]+\.test\.mjs", c)
                    ]
                )
                == 1
            )
            assert all(
                c == "M\truntime/worker.mjs" or c.startswith("A\ttests/")
                for c in changes
            ), changes
        # Four existing test modules, plus the new repair regression.
        modules = 3
    rework = steps.get("implementation", {}).get("rework") or {}
    rebase = (rework.get("assessment") or {}).get("private_rebase")
    if identity != root and rebase:
        # The second Task now includes the first merged Task as its frozen parent.
        parent = rebase["target_revision"]
        assert publication["target_revision"] == parent
        assert (
            subprocess.check_output(
                ["git", "-C", repository, "show", "-s", "--format=%P", source],
                text=True,
            ).strip()
            == parent
        )
        changed = subprocess.check_output(
            ["git", "-C", repository, "diff", "--name-only", parent, source], text=True
        ).splitlines()
        if out.name.startswith("p5-j2-"):
            (test,) = [
                f
                for f in changed
                if re.fullmatch(r"tests/(labour|quantity)\.test\.mjs", f)
            ]
            (oracle,) = [
                f
                for f in changed
                if f.startswith(f"tests/.devdesk/{runtime['owner_id']}/")
            ]
            assert set(changed) == {"runtime/worker.mjs", test, oracle}
        else:
            (module,) = [
                f.split("/")[2].split(".")[0]
                for f in changed
                if re.fullmatch(r"ui/web/(labour|quantity)\.mjs", f)
            ]
            assert set(changed) == {
                f"ui/web/{module}.mjs",
                f"tests/{module}.test.mjs",
                f"tests/.devdesk/{runtime['owner_id']}/{module}-hint.test.mjs",
            }
        modules = 2
    run_tests(
        out,
        repository,
        source,
        results["regression"]["image_digest"],
        modules=modules,
    )
    if identity == root:
        run_tests(
            out,
            repository,
            candidate,
            results["merge_regression"]["image_digest"],
            modules=modules,
        )
        if out.name in ("p5-j2-20261214", "p5-j2-fixed-20261214") or repair_base:
            from settlement_challenge import check

            check(
                out, repository, candidate, results["merge_regression"]["image_digest"]
            )
    return {
        "instance": identity,
        "source": source,
        "candidate": candidate,
        "pull_number": pr["number"],
        "tests": {
            k: results[k]["counts"]
            for k in ("regression", "merge_regression", "red", "green")
            if k in results
        },
    }


def audit(args):
    if not __debug__:
        raise RuntimeError("Evidence verification requires Python assertions")
    out, client, tree, pending = context()
    assert len(pending) == int(args.candidate) and len(tree) == 3
    root = next(iter(tree))
    repository = (
        out / "host/data/software-development/projects" / client.project / "repository"
    )
    audit_agent_reads(out, repository.parent, tree)
    rows = [
        audit_instance(
            client,
            out,
            repository,
            identity,
            view,
            root,
            preview=args.candidate and identity == root,
        )
        for identity, view in tree.items()
    ]
    assert len({row["pull_number"] for row in rows}) == 3
    # The last child merge is already the parent's source. Verify official
    # tests for the first child's distinct merge commit as well.
    covered = {item["source"] for item in rows}
    for child in rows[1:]:
        merged = child["candidate"]
        if merged not in covered:
            outputs = trial.load(out / (child["instance"] + "-outputs.json"))
            image = outputs["merge_regression"]["image_digest"]
            run_tests(out, repository, merged, image, modules=1)
            covered.add(merged)
    commit = rows[0]["candidate"]
    if args.candidate:
        trial.write(
            out / "candidate-proof.json",
            {"instances": rows, "request": pending[0]["id"]},
        )
        print("Verified candidate, no approval sent", commit)
        return
    assert (
        subprocess.check_output(
            ["git", "-C", out / "loopback/trial.git", "rev-parse", "main"], text=True
        ).strip()
        == commit
    )
    receipts = [trial.load(file) for file in (out / "approvals").glob("*-receipt.json")]
    assert len(receipts) >= 4
    actors = collect_agents(client, out, tree)
    assert set(actors["signed_gates"]) == {
        "requirements_review",
        "design_review",
        "plan_review",
        "approval",
    }
    assert len({a["harness"] for a in actors["actors"]}) == 5
    source = trial.load(out / "sender.json")
    host = trial.connect()
    trial.observe(host)
    record = trial.current_ticket()
    ticket = record["value"]
    assert ticket["target_root"] == root and ticket["status"] in (
        "reported",
        "accepted",
    )
    proof = ticket["report"]["package"]
    assert proof["commit"] == commit and proof["signature"]["status"] == "trusted"
    assert proof["signature"]["publisher"] == "construction-daily"
    assert proof["source_regression"]["candidate"] == rows[0]["source"]
    assert proof["candidate_regression"]["candidate"] == commit
    steps = {s["step"]: s for s in tree[root]["runtime"]["steps"]}
    outputs = trial.load(out / (root + "-outputs.json"))
    for field, name in (
        ("source_regression", "regression"),
        ("candidate_regression", "merge_regression"),
    ):
        evidence = proof[field]
        step, output = steps[name], outputs[name]
        assert evidence["execution_id"] == step["id"]
        assert evidence["output_id"] == step["outputs"]["result"]
        assert evidence["input_digest"] == step["input_digest"]
        assert (
            evidence["operation_id"] == step["tool_call_id"] == output["operation_id"]
        )
        assert evidence["recipe_digest"] == output["execution"]["recipe_digest"]
        assert evidence["counts"] == output["counts"]
        assert evidence["image_digest"] == output["image_digest"]
    ref = proof["archive"]
    assert ref["project_id"] == source["project_id"]
    with host.request("/materials/content", {**source, "reference": ref}) as response:
        binary = response.read()
    assert (
        hashlib.sha256(binary).hexdigest() == ref["sha256"] == proof["archive_sha256"]
    )
    (out / "delivered.zip").write_bytes(binary)
    check = host.call("domain.review", archive=base64.b64encode(binary).decode())
    assert (
        check["review_digest"] == proof["review_digest"]
        and check["signature"] == proof["signature"]
    )
    with ZipFile(io.BytesIO(binary)) as package:
        assert json.loads(package.read("manifest.json"))["id"] == "construction-daily"
        paths = ("ui/web/quantity.mjs", "ui/web/labour.mjs")
        if out.name.startswith("p5-j2-"):
            paths = ("runtime/worker.mjs",)
            worker = package.read(paths[0])
            assert (
                hashlib.sha256(worker).hexdigest()
                != trial.load(out / "unimplemented.json")["worker"]
            )
            assert (
                "请实现左表结算" not in worker.decode()
                and "请实现右表结算" not in worker.decode()
            )
            baseline = trial.load(out / "discovery.json")["revision"]
            changed = subprocess.check_output(
                ["git", "-C", repository, "diff", "--name-only", baseline, commit],
                text=True,
            ).splitlines()
            assert set(changed) >= {
                paths[0],
                "tests/quantity.test.mjs",
                "tests/labour.test.mjs",
            }
            assert all(f == paths[0] or f.startswith("tests/") for f in changed)
        for path in paths:
            assert package.read(path) == subprocess.check_output(
                ["git", "-C", repository, "show", commit + ":" + path]
            )
    report = {
        "root": root,
        "roles": tree[root]["runtime"]["role_agent_bindings"],
        "delegation": ticket["id"],
        "report_digest": ticket["report_digest"],
        "package": proof,
        "instances": rows,
        "decisions": [r["request"] for r in receipts],
    }
    trial.write(out / "engineering-proof.json", report)
    print("Verified returned archive", ref["sha256"])
    if args.review_digest:
        assert (
            ticket["status"] == "reported"
            and args.review_digest == ticket["report_digest"]
        )
        accepted = host.call(
            "workflow.delegation.review",
            **source,
            command_id=uuid4().hex,
            delegation_id=ticket["id"],
            expected_revision=record["revision"],
            report_digest=args.review_digest,
        )
        trial.write(out / "accepted.json", accepted)
        print("Source accepted delegated result", ticket["id"])


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    action = parser.add_mutually_exclusive_group()
    action.add_argument(
        "--candidate", action="store_true", help="Run before manually reviewing the PR"
    )
    action.add_argument("--review-digest")
    audit(parser.parse_args())
