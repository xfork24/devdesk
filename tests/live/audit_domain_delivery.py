"""Verify a completed domain release against recorded receipts and actual Git/GitHub."""
import argparse
import atexit
import hashlib
import io
import json
import re
import sqlite3
import subprocess
from contextlib import ExitStack, closing
from pathlib import Path
from urllib.parse import quote
from zipfile import ZipFile

from engineering_evidence import (
    check_publication,
    check_scope,
    check_tree,
    operation_evidence,
)
from export_evidence import (
    evidence_roots,
    feature_database,
    packed_artifact,
    read_payload,
    record_reader,
)
from verify_project_regression import check_merge, verify

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("report", type=Path)
parser.add_argument("--github-repo", required=True)
parser.add_argument("--data-root", type=Path, help="Existing Host dataset used by the observed workflow")
parser.add_argument("--require-packaged-handlers", action="store_true")
parser.add_argument("--require-delivery-evidence", action="store_true")
args = parser.parse_args()
if not __debug__:
    parser.error("Evidence verification requires enabled assertions")
root = args.report.resolve()
context = json.loads((root / "context.json").read_text())
views = json.loads((root / "latest-tree.json").read_text())
repo = args.github_repo
check_scope(context, repo)
check_tree(views, context["root"], context["project"])
data_root = args.data_root or root / "data"
verified = verify(None, context['root'], data_root, context=context, saved=root)
dataset, project = evidence_roots(data_root, context["project"])
stack = ExitStack()
atexit.register(stack.close)
hot = stack.enter_context(closing(sqlite3.connect((project / 'project.sqlite3').as_uri() + '?mode=ro', uri=True)))
hot.execute('BEGIN')
db = stack.enter_context(feature_database(hot, project, context["feature"]))
stored = record_reader(db, project, context["feature"])
seen = set()
with sqlite3.connect(f"{(dataset / 'domain-packages.sqlite3').as_uri()}?mode=ro", uri=True) as registry:
    original_digest, = registry.execute(
        "SELECT digest FROM domain_projects WHERE project=?",
        (context["project"],),
    ).fetchone()
    package_digest, package_id, archive = registry.execute(
        "SELECT digest,id,zip FROM domain_packages WHERE digest=?",
        (context["domain_digest"],),
    ).fetchone()
    if not archive:
        row = registry.execute("SELECT location FROM domain_package_archives WHERE digest=?",
                               (package_digest,)).fetchone()
        location = json.loads(row[0])
        if location["kind"] == "material":
            delivery = location["delivery"]
            pin = delivery["source"]
            assert delivery["status"] == "sealed" and delivery["owner"]["role"] == "builder"
            assert delivery["owner"]["project_id"] == pin["project_id"]
            assert delivery["delivery_id"] == pin["material_id"] and delivery["sha256"] == package_digest
            assert delivery["delivery_ref"] == "builtin-devdesk-delivery-archive:1"
            assert delivery["spec_refs"] == ["builtin-devdesk-spec-archive:1"]
        else:
            assert location["kind"] == "legacy_material"
            pin = location["source"]
        assert pin["sha256"] == package_digest and pin["media_type"] == "application/zip"
        assert pin["purpose"] in ("package", "domain-package")
        _, owner = evidence_roots(data_root, pin["project_id"])
        assert re.fullmatch("[A-Za-z0-9_-]+", pin["material_id"])
        path = owner / "artifacts" / ("project-" + pin["project_id"]) / "root/materials" / (pin["material_id"] + ".bin")
        assert path.resolve() == path and owner.resolve() == owner
        with closing(sqlite3.connect((owner / "project.sqlite3").as_uri() + "?mode=ro", uri=True)) as source:
            archive = path.read_bytes() if path.is_file() else packed_artifact(source, owner, package_digest)
        assert archive is not None and len(archive) == pin["size"]
    if original_digest != package_digest:
        original_domain = registry.execute(
            "SELECT id FROM domain_package_identities WHERE digest=?", (original_digest,),
        ).fetchone()
        assert original_domain == (package_id,), "execution package belongs to a different domain"
assert package_digest == context["domain_digest"] == hashlib.sha256(archive).hexdigest()
with ZipFile(io.BytesIO(archive)) as installed:
    manifest = json.loads(installed.read("manifest.json"))
reporter_paths = (manifest.get("extensions", {}).get("engineering.tests/1", {}).get("resources", {}).get("reporters")
                  or manifest["runtime"].get("test_reporters", {}))

def payload(value):
    return read_payload(hot, db, project, value)

def gh(path):
    return json.loads(subprocess.check_output(["gh", "api", "repos/" + repo + "/" + path], text=True))

def outputs(v):
    result = {}
    for step in v["runtime"]["steps"]:
        assert step["status"] in ("completed", "skipped")
        for key, identifier in step["outputs"].items():
            item = stored("workflow_output", identifier)
            assert item["execution_id"] == step["id"] and item["port"] == key
            result[step["step"], key] = payload(item["value"])
    return result

def read_packaged_configuration(installed, ref, expected_kind=None):
    source, revision = ref.rsplit(":", 1)
    expected_revision = int(revision)
    manifest = json.loads(installed.read("configurations/manifest.json"))
    types = manifest.get("types", {})
    candidates = (
        list(types.get(expected_kind, []))
        if expected_kind is not None
        else [path for paths in types.values() for path in paths]
    )
    suffix = f"{source}-v{revision}.json"
    ordered = sorted(candidates, key=lambda item: (not (item == suffix or item.endswith(f"/{suffix}")), item))
    for relative in ordered:
        row = json.loads(installed.read(f"configurations/{relative}"))
        if (
            row.get("identity") == source
            and row.get("revision") == expected_revision
            and (expected_kind is None or row.get("type") == expected_kind)
        ):
            return row
    fallback = f"configurations/{suffix}"
    if fallback in installed.namelist():
        row = json.loads(installed.read(fallback))
        assert (expected_kind is None or row["type"] == expected_kind) and row["identity"] == source and row["revision"] == expected_revision
        return row
    raise KeyError(f"Packaged configuration not found: {ref} ({expected_kind or 'any'})")


def packaged_workflow(ref):
    with ZipFile(io.BytesIO(archive)) as installed:
        return read_packaged_configuration(installed, ref, "workflow")["data"]


def verify_plan_lineage(view, expected_ref):
    runtime = view["runtime"]
    instance = view["record"]["id"]
    revision = runtime["active_plan_revision_id"]
    lineage = []
    while revision is not None:
        assert revision not in lineage, "Cyclic plan lineage"
        lineage.append(revision)
        immutable, raw = db.execute(
            "SELECT immutable,data FROM governance_records WHERE type='workflow_plan_revision' AND id=?",
            (revision,),
        ).fetchone()
        plan = json.loads(raw)
        assert immutable and plan["instance_id"] == instance
        if len(lineage) == 1:
            assert plan["workflow_ref"] == runtime["workflow_ref"]
        parent = plan["parent_revision_id"]
        if parent is None:
            assert plan["workflow_ref"] == expected_ref
        else:
            assert plan["plan"]["base_workflow_ref"] == expected_ref
        revision = parent
    assert lineage, "Missing active plan revision"
    return lineage


root_flow = views[context["root"]]
root_ref = context.get("workflow_ref") or context["defaults"]["workflow_ref"]
root_steps = packaged_workflow(root_ref)["steps"]
task_ref = next(step["executor"]["workflow_ref"] for step in root_steps if step["key"] == "implementation")
packaged_refs = {key: root_ref if key == context["root"] else task_ref for key in views}
plan_lineages = {key: verify_plan_lineage(view, packaged_refs[key]) for key, view in views.items()}

def bound_model(binding, agent_ref):
    if "model" in binding:
        return binding["model"]
    assert binding["$source"] == "runtime_binding"
    assert binding["agent_configuration"]["agent_ref"] == agent_ref
    with ZipFile(io.BytesIO(archive)) as installed:
        def configuration(ref, kind):
            return read_packaged_configuration(installed, ref, kind)

        agent = configuration(agent_ref, "agent")
        capability = configuration(agent["capability_ref"], "capability")
    with sqlite3.connect(f"{(dataset / 'global.sqlite3').as_uri()}?mode=ro", uri=True) as catalog:
        model, = catalog.execute("SELECT data FROM source_definitions WHERE reference=? AND type='model'",
                                 (capability["model_ref"],)).fetchone()
    return json.loads(model)["model"]

def mixed_harness_evidence():
    expected = {
        context["root"]: {"requirements": "pi", "requirements_review": "dsh", "design": "opencode",
                          "design_review": "dsh", "planning": "opencode", "plan_review": "dsh", "review": "zcode"},
        next(identity for identity in views if identity != context["root"]):
            {"tests": "dsh", "implementation": "mcode", "review": "dsh"},
    }
    evidence = []
    for instance, roles in expected.items():
        by_key = {step["step"]: step for step in views[instance]["runtime"]["steps"]}
        for key, provider in roles.items():
            step = by_key[key]
            row = db.execute(
                """SELECT sessions.runtime_binding, turns.consumed, turns.status
                FROM sessions JOIN turns ON turns.session_id = sessions.id
                WHERE sessions.id = ? AND turns.id = ?""", (step["session_id"], step["turn_id"]),
            ).fetchone()
            assert row and row[1:] == (1, "completed"), (instance, key)
            binding = payload(json.loads(row[0]))
            assert binding["installation"]["key"]["provider"] == provider, (instance, key)
            model = "gpt-6.2-sol" if provider == "codex" else "MiniMax-M3.1-Flash"
            assert bound_model(binding, step["agent_revision_id"]) == model, (instance, key)
            worker = db.execute(
                """SELECT e.operation_id, e.container_id, e.image_digest
                FROM conversation_events AS event JOIN executions AS e
                ON e.session_id = event.session_id AND event.deduplication_key = e.id || ':stop-proof'
                WHERE event.turn_id = ? AND event.kind = 'status' AND e.kind = 'harness'
                AND e.writer_revoked = 1 AND e.container_id IS NOT NULL""", (step["turn_id"],),
            ).fetchall()
            assert len(worker) == 1 and re.fullmatch(r"sha256:[a-f0-9]{64}", worker[0][2]), (instance, key)
            operation, container, image = worker[0]
            observed = {"instance": instance, "step": key, "harness": provider,
                        "model": model, "turn": step["turn_id"], "operation": operation,
                        "container": container, "image": image}
            if provider == "zcode":
                bridge_reads = []
                for call_id, raw in db.execute(
                    """SELECT id, data FROM governance_records WHERE type='platform_call'
                    AND json_extract(data, '$.workflow_authority.execution_id')=?
                    AND json_extract(data, '$.status')='succeeded'
                    AND json_extract(data, '$.handler')='workflow.outputs.read'""", (step["id"],),
                ):
                    caller = payload(json.loads(raw)["request"])["caller"]
                    assert caller["turn_id"] == step["turn_id"] and caller["operation_id"] == operation
                    assert caller["request_id"]["kind"] == "bridge"
                    bridge_reads.append(call_id)
                assert bridge_reads, "Missing native ZCode reads through the Host MCP bridge"
                observed["bridge_reads"] = bridge_reads
            evidence.append(observed)
    manager = json.loads((root / "latest-manager.json").read_text())["record"]["data"]
    manager_row, = db.execute("SELECT runtime_binding FROM sessions WHERE id=?", (manager["session_id"],)).fetchone()
    binding = payload(json.loads(manager_row))
    assert manager["status"] == "closed" and bound_model(binding, manager["agent_revision_id"]) == "gpt-6.2-sol"
    assert binding["installation"]["key"]["provider"] == "codex"
    return evidence

stages = []
for ident, view in views.items():
    assert view["runtime"]["status"] == "completed"
    values = outputs(view)
    publish = values["source_publish", "result"]
    publication = values["publication", "result"]
    merged = values["merge", "result"]
    source_regression = values["regression", "result"]
    candidate_regression = values["merge_regression", "result"]
    pr = publication["pull_request"]
    check_publication(context, ident, view["runtime"], publication, context["feature"])
    check_merge(merged, publication)
    assert pr["number"] not in seen
    seen.add(pr["number"])
    remote = gh(f"pulls/{pr['number']}")
    assert remote["merged"] and remote["merge_commit_sha"] == merged["revision"]
    assert remote["head"]["sha"] == pr["head"] and remote["base"]["ref"] == pr["base_branch"]
    assert remote["head"]["ref"] == pr["head_branch"]
    assert remote["base"]["repo"]["full_name"] == remote["head"]["repo"]["full_name"] == repo
    commit = gh("git/commits/" + merged["revision"])
    assert commit["tree"]["sha"] == publication["tree"]
    assert commit["parents"][0]["sha"] == publication["target_revision"]
    reference = gh("branches/" + quote(pr["base_branch"], safe=""))
    tip = reference["commit"]["sha"]
    if ident == context["root"]:
        assert tip == merged["revision"]
        workspace = hot
    else:
        # A later Task may have advanced the same Feature branch.
        subprocess.run(["git", "-C", str(project / "repository"), "merge-base", "--is-ancestor",
                        merged["revision"], tip], timeout=20, check=True)
        workspace = db
    checkout = workspace.execute("SELECT unique_key FROM extension_resources WHERE extension_id='engineering.git' AND resource_type='workspace' AND json_extract(data,'$.branch')=?", (pr["base_branch"],)).fetchone()
    if checkout and Path(checkout[0]).is_dir():
        path = Path(checkout[0]).resolve()
        assert path.is_relative_to(project.resolve())
        assert subprocess.check_output(["git", "-C", path, "rev-parse", "HEAD"], text=True).strip() == tip
        assert not subprocess.check_output(["git", "-C", path, "status", "--porcelain"], text=True)
    else:
        assert verified["sealed"], "Missing synchronized workspace"
    row = {"instance": ident, "flow": view["runtime"]["workflow_ref"], "pr": pr["number"], "url": pr["url"],
           "source": publish["revision"], "candidate": publication["revision"], "target": publication["target_revision"],
           "merged": merged["revision"], "tree": publication["tree"], "base_branch": pr["base_branch"],
           "target_protected": reference["protected"], "source_regression": source_regression["operation_id"],
           "candidate_regression": candidate_regression["operation_id"],
           "regression_counts": {"source": source_regression["counts"], "candidate": candidate_regression["counts"]},
           "regression_containers": [source_regression["container_id"], candidate_regression["container_id"]],
           "synchronized": True}
    if ident != context["root"]:
        red, green = values["red", "result"], values["green", "result"]
        row["red"] = {"failed": red["counts"]["failed"], "operation": red["operation_id"], "revision":red["candidate"]}
        row["green"] = {"passed":green["counts"]["passed"], "operation":green["operation_id"], "revision":green["candidate"]}
    else:
        assert pr["base_branch"] == context["mainline"]
    stages.append(row)
assert len({container for row in stages for container in row["regression_containers"]}) == 2 * len(stages)

mode = context.get("mode", "agent-workflow")
drivers = [json.loads(row[0]) for row in db.execute(
    "SELECT data FROM governance_records WHERE type='workflow_driver' AND definition_id=?", (context["root"],))]
if args.require_delivery_evidence:
    if mode == "manual":
        assert {driver["mode"] for driver in drivers} <= {"manual"}
        actions = [json.loads(line) for line in (root / "manual-actions.jsonl").read_text().splitlines()]
        assert {row["instance"] for row in actions if row["method"] == "workflow.complete"} == set(views)
        assert {row["instance"] for row in actions if row["method"] == "workflow.step.dispatch"} == set(views)
    else:
        assert drivers and {driver["mode"] for driver in drivers} == {mode}
dispatch_actors = {}
for (raw,) in db.execute(
    "SELECT d.data FROM governance_records p JOIN governance_records d "
    "ON d.id=json_extract(p.data,'$.decision_id') WHERE p.type='workflow_dispatch'"):
    decision = json.loads(raw)
    if decision["root_instance_id"] == context["root"]:
        kind = decision["actor"]["kind"]
        dispatch_actors[kind] = dispatch_actors.get(kind, 0) + 1
if args.require_delivery_evidence:
    expected = {"manual": {"human"}, "rust": {"driver"}, "agent-workflow": {"controller", "segment"},
                "agent-auto": {"controller", "segment"}}[mode]
    assert dispatch_actors and set(dispatch_actors) <= expected
signers = next(entry['signers'] for entry in verified['instances'] if entry['id'] == context['root'])
creation_plans = []
for (record,) in db.execute("SELECT data FROM governance_records WHERE type='platform_publish_stage'"):
    action = payload(json.loads(record)["action"])
    if action.get("PlannedDeliveryPullRequest"):
        plan = action["PlannedDeliveryPullRequest"]
        if plan["request"]["merge"] not in views:
            continue
        assert plan["creation"]["head"] == plan["request"]["head_branch"]
        assert plan["creation"]["base"] == plan["request"]["base_branch"]
        actual = next(row for row in stages if row["instance"] == plan["request"]["merge"])
        created = gh(f"pulls/{actual['pr']}")
        assert created["title"] == plan["creation"]["title"]
        assert created["body"].replace("\r\n", "\n") == plan["creation"]["body"]
        creation_plans.append(plan["request"]["merge"])
reporters = {}
evidence_decisions = {identity: {} for identity in views}
observations = {effect: payload(json.loads(data)["result"]) for effect, data in db.execute(
    "SELECT definition_id,data FROM governance_records WHERE type='platform_effect_observation' AND json_extract(data,'$.phase')='domain-authorization'")}
for effect, call, record in db.execute(
    """SELECT intent.id,intent.definition_id,intent.data FROM governance_records AS intent
       JOIN governance_records AS call ON call.id=intent.definition_id AND call.type='platform_call'
       WHERE intent.type='platform_effect_intent' AND json_extract(call.data,'$.root_instance_id')=?""",
    (context["root"],),
):
    plan = payload(json.loads(record)["plan"])
    action = payload(plan["action"])
    checks = plan.get("domain_checks", [])
    if not checks and plan.get("domain_check"):
        checks = [plan["domain_check"]]
    for check in checks:
        raw, = db.execute("SELECT data FROM governance_records WHERE id=? AND type='platform_call'", (call,)).fetchone()
        call_data = json.loads(raw)
        if call_data["status"] == "succeeded":
            assert check["handler"] == "software-development.delivery.authorize"
            operation = check["input"]["operation"]
            assert operation == call_data["handler"]
            assert observations[effect] == {"Ok": {"allowed": True}}
            instance = payload(call_data["request"])["instance_id"]
            for fact in check["input"]["facts"].values():
                assert re.fullmatch("[a-f0-9]{64}", fact["output_digest"])
                assert fact["execution_id"]
            evidence_decisions[instance][operation] = effect
    # The production engineering adapter seals the concrete test under EngineExtension.plan.
    test = action.get("EngineExtension", {}).get("plan", action).get("Test", {})
    if test.get("reporter"):
        reporter = test["reporter"]
        reporter_path = reporter_paths[test["recipe"]["runner"]]
        assert (hashlib.sha256(reporter["content"].encode()).hexdigest()
                == reporter["digest"] == manifest["files"][reporter_path])
        reporters[test["operation_id"]] = reporter["digest"]
if args.require_packaged_handlers:
    assert set(creation_plans) == set(views)
    assert all(row[key] in reporters for row in stages for key in ("source_regression", "candidate_regression"))
    assert all(row[phase]["operation"] in reporters for row in stages if "red" in row for phase in ("red", "green"))
if args.require_delivery_evidence:
    for identity, view in views.items():
        frozen = packaged_workflow(packaged_refs[identity])
        assert "delivery_policy" not in frozen
        assert frozen["operation_evidence"]["git.delivery"]["checks"]["$completion"] == ["delivery_receipt"]
        ref = view["runtime"]["workflow_ref"]
        if ref != packaged_refs[identity]:
            raw, = db.execute("SELECT data FROM source_definitions WHERE type='workflow' AND reference=?",
                              (ref,)).fetchone()
            active = json.loads(raw)
            assert operation_evidence(active) == operation_evidence(frozen)
            for policy in ("completion", "review_policies", "rework_policies"):
                assert active.get(policy) == frozen.get(policy), policy
        completion = [json.loads(raw) for (raw,) in db.execute(
            "SELECT data FROM governance_records WHERE type='workflow_completion_evidence' AND definition_id=?",
            (identity,),
        )]
        assert any(row["contract"] == "git.delivery" and row["decision"]["allowed"] is True
                   for row in completion), "Missing authorized workflow completion"
    for operations in evidence_decisions.values():
        assert set(operations) == {"workspace.target", "git.source.publish", "git.delivery.open", "git.delivery.merge"}
result = {"domain_digest": package_digest, "domain_version": manifest["version"],
          "root":context["root"], "repository":repo, "mode":mode,
          "workflows":stages,"published_creation_plans":creation_plans,"frozen_reporters":reporters,
          "human_decisions":sum(bool(s['request_id']) for s in signers.values()),"step_confirmations":len(signers),
          "signers":signers,"sealed":verified["sealed"],
          "dispatch_actors":dispatch_actors,"plan_lineages":plan_lineages,
          "domain_evidence_decisions":evidence_decisions}
if mode == "agent-auto":
    from workflow_observer import audit_automatic_plan
    result["planning"] = audit_automatic_plan(context, db, hot, stored, root_steps, plan_lineages[context["root"]][-1])
if (context.get("standard_ref") or "").rsplit(":", 1)[0] == "software-development.standard-mixed-harness-engineering":
    result["native_harness_turns"] = mixed_harness_evidence()
(root / "delivery-audit.json").write_text(json.dumps(result,indent=2,ensure_ascii=False)+"\n")
print(json.dumps(result,ensure_ascii=False))
