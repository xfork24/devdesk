#!/usr/bin/env python3
"""Check ownership and reference closure for the core and software catalogs."""
import importlib.util
import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2] / "plugins"
COVERAGE = json.loads(Path(__file__).with_name("role-coverage.json").read_text())
RELEASED = json.loads(Path(__file__).with_name("released-workflows.json").read_text())
REFERENCE_FIELDS = (
    "capability_ref",
    "rsi_agent_ref",
    "role_ref",
    "role_refs",
    "model_ref",
    "harness_ref",
    "sandbox_ref",
    "model_catalog_ref",
    "spec_refs",
    "skills",
    "tools",
    "model_providers",
    "root_workflow_refs",
)


def check_agent_matrix(sources, archived):
    """Check current Agent -> Capability references, including short and legacy names."""
    six = {"glm-5-3", "glm-5-3-flash", "minimax-m3", "minimax-m3-1-flash", "deepseek-pro", "deepseek-flash"}
    supported = {
        "codex": {"gpt-6-2-sol-high", "gpt-6-3-astra-high"},
        "claude-code": {"claude-opus-5-6-high", "claude-sonnet-5-6-high", "claude-fable-5-2-high"},
        "dsh": six, "pi": six,
        "opencode": six | {"glm-5-4", "minimax-m4"},
        "mcode": {"minimax-m3", "minimax-m3-1-flash", "minimax-m4"},
        "zcode": {"glm-5-3", "glm-5-3-flash", "glm-5-4"},
    }
    expected = {(driver, f"builtin-model-{model}") for driver, models in supported.items() for model in models}
    records = {f"{s['identity']}:{s['revision']}": s for s in sources}
    latest = {}
    for key, s in records.items():
        if key not in archived and (s["identity"] not in latest or s["revision"] > latest[s["identity"]]["revision"]):
            latest[s["identity"]] = s
    roles = {f"{s['identity']}:{s['revision']}": set() for s in latest.values() if s["type"] == "role"}
    for agent in latest.values():
        if agent["type"] != "agent" or agent["role_ref"] not in roles:
            continue
        capability = records[agent["capability_ref"]]
        harness = capability["harness_ref"].split(":")[0]
        model = capability["model_ref"].split(":")[0]
        driver = re.sub("-(managed|multi-provider)$", "", harness.removeprefix("builtin-harness-"))
        if agent["role_ref"] not in capability.get("role_refs", [agent["role_ref"]]):
            raise ValueError(f"{agent['identity']}: capability does not support {agent['role_ref']}")
        roles[agent["role_ref"]].add((driver, model))
    for role, actual in roles.items():
        if missing := sorted(expected - actual):
            raise ValueError(f"{role}: missing Harness/Model pairs: {missing}")
    if roles:
        print(f"check-defaults: {len(roles)} roles x {len(expected)} Harness/Model pairs")


def script(relative):
    """A sibling script, loaded by path because this check runs isolated."""
    path = ROOT.parent / relative
    spec = importlib.util.spec_from_file_location(path.stem.replace("-", "_"), path)
    loaded = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(loaded)
    return loaded


def split(reference):
    identity, _, revision = reference.rpartition(":")
    return identity, int(revision)


def carried(references, identity):
    """The newest revision of `identity` in a capability's list, 0 when absent."""
    return max((r for i, r in map(split, references) if i == identity), default=0)


def tool_names(root):
    """Tool reference -> the name an agent calls, for every platform tool of the kernel."""
    tools = [json.loads(p.read_text()) for p in sorted((root / "kernel").glob("*/tools/*.json"))]
    return {f"{t['identity']}:{t['revision']}": t["data"]["qualified_name"]
            for t in tools if t["data"].get("qualified_name")}


def told_to_call(text, names):
    """The platform tools a piece of guidance names."""
    words = set(re.findall(r"[A-Za-z_]+(?:\.[A-Za-z_]+)+", text))
    return words & set(names.values())


def check_role_coverage(sources, archived, coverage, guidance=None, names=None):
    """A plan or a runtime switch may pick any combination of a role, so each one carries
    the role's skills, tools and Specs, exactly the skills the current workflows name, and every
    platform tool its skills (`guidance`: skill reference -> text) and steps tell it to call."""
    guidance, names = guidance or {}, names or {}
    records = {f"{s['identity']}:{s['revision']}": s for s in sources}
    latest = {}
    for key, s in records.items():
        if key not in archived and s["revision"] > latest.get(s["identity"], {"revision": 0})["revision"]:
            latest[s["identity"]] = s
    problems, regular = [], {}
    for agent in (s for s in latest.values() if s["type"] == "agent"):
        capability = records.get(agent["capability_ref"])
        role = split(agent["role_ref"])[0]
        special = next((rule for prefix, rule in coverage["specialists"].items()
                        if agent["identity"].startswith(prefix)), None)
        rule = special or coverage["roles"].get(role)
        if capability is None or rule is None:
            problems.append(f"{agent['identity']}: role {role} has no entry in role-coverage.json")
            continue
        if special and special["role"] != role:
            problems.append(f"{agent['identity']}: specialist of {special['role']} serves {role}")
        if not special:
            regular.setdefault(role, []).append((agent["identity"], capability))
        held = {names.get(tool) for tool in capability.get("tools", [])} | set(rule.get("not_its_call", []))
        carried_ids = [split(s)[0] for s in capability.get("skills", [])]
        for identity in sorted({i for i in carried_ids if carried_ids.count(i) > 1}):
            # The agent reads all of them, so an old rule contradicts the current one.
            problems.append(f"{agent['identity']}:{agent['revision']} carries several revisions of {identity}")
        for skill in capability.get("skills", []):
            for name in sorted(told_to_call(guidance.get(skill, ""), names) - held):
                problems.append(f"{agent['identity']}:{agent['revision']} has no {name}, {skill} tells it to call it")
        if not capability.get("spec_refs"):
            # A discussion loads only these. A page shows the empty list as not selected.
            problems.append(f"{agent['identity']}:{agent['revision']} selects no Spec")
        for field in ("skills", "tools", "spec_refs"):
            for identity, minimum in map(split, rule.get(field, [])):
                # Existing projects keep their admission floor. A new package
                # must also ship its current guidance in every combination.
                if field == "skills" and identity in latest:
                    minimum = max(minimum, latest[identity]["revision"])
                found = carried(capability.get(field, []), identity)
                if found < minimum:
                    problems.append(f"{agent['identity']}:{agent['revision']} carries {identity}:{found or '-'}, "
                                    f"{role} needs {minimum}")
    for role, agents in regular.items():
        for identity, _ in map(split, coverage["roles"][role]["skills"]):
            revisions = {carried(c["skills"], identity) for _, c in agents}
            if len(revisions) > 1:
                problems.append(f"{role}: combinations carry different revisions of {identity}: {sorted(revisions)}")

    def steps(value):
        if isinstance(value, dict):
            if value.get("required_skill_refs") or value.get("task_instructions"):
                yield (value.get("executor") or value).get("role_ref"), value
            for child in value.values():
                yield from steps(child)
        elif isinstance(value, list):
            for child in value:
                yield from steps(child)

    for workflow in (s for s in latest.values() if s["type"] == "workflow"):
        for role, step in steps(workflow["data"]):
            for identity, capability in regular.get(split(role)[0], []) if role else []:
                missing = set(step.get("required_skill_refs", [])) - set(capability["skills"])
                missing |= told_to_call(step.get("task_instructions", ""), names) - {
                    names.get(tool) for tool in capability.get("tools", [])}
                if missing:
                    problems.append(f"{workflow['identity']} step {step.get('key')}: {identity} lacks {sorted(missing)}")
    if problems:
        raise ValueError("role coverage:\n  " + "\n  ".join(sorted(set(problems))))
    if regular:
        print(f"check-defaults: {len(regular)} roles carry their required skills, tools and Specs in every combination")


# Records a page still opens although new installs no longer ship them.
HISTORICAL = {"builtin-devdesk-agent-domain-analyst:1"}  # old discussions keep their rule review


def check_page_references(root, published):
    """A page that names a fixed kernel revision breaks on a new data set once that revision is replaced."""
    problems = []
    for folder in (root / "web/src", *sorted(root.glob("plugins/*/web/src"))):
        for path in sorted(p for p in folder.rglob("*") if p.suffix in (".ts", ".tsx")):
            for reference in re.findall(r"""["'`](builtin-[a-z0-9.-]+:\d+)["'`]""", path.read_text()):
                if reference not in published | HISTORICAL:
                    problems.append(f"{path.relative_to(root)} names {reference}")
    if problems:
        raise ValueError("unpublished revisions in pages:\n  " + "\n  ".join(problems))
    print("check-defaults: pages name published kernel revisions")


def check_released_kernel(published, named):
    """A package that was released keeps the kernel revisions it binds, or a newer Host refuses to install it."""
    if missing := sorted(set(named) - published):
        raise ValueError(f"released packages bind {missing}: keep these kernel revisions beside the newer ones")


def entity_types(package):
    """The entity types a package declares, by reference."""
    folder = next((package / a["directory"] for a in json.loads((package / "domain.json").read_text()).get("assets", [])
                   if a["prefix"] == "configurations/entity-types"), package / "configurations/entity-types")
    return {name: kind for path in sorted(folder.glob("*.json")) for name, kind in json.loads(path.read_text()).items()}


def workflow_lists(package):
    """Every list by which a run gets something because of its workflow: the entity type
    that starts it and the services its manager may call."""
    lists = {f"entity type {name}": list(kind["workflows"])
             for name, kind in entity_types(package).items() if kind.get("workflows")}
    for path in sorted(package.glob("services/*/service.json")):
        service = json.loads(path.read_text())
        for dependency in service.get("dependencies", []):
            if "workflows" in dependency:
                lists[f"{service['id']} calls {dependency['service']}"] = dependency["workflows"]
    return lists


def check_released_workflows(package, released):
    """A run keeps the workflow revision it started with. A revision that was released in a
    list stays there, or the runs that still use it lose their services at the next upgrade."""
    current, problems = workflow_lists(package), []
    for place, references in released.items():
        for reference in references:
            if reference not in current.get(place, []):
                problems.append(f"{place} no longer names {reference}: add it back beside the newer revision")
    for place, references in current.items():
        for reference in references:
            if reference not in released.get(place, []):
                problems.append(f"{place} names {reference}: record it in scripts/check/released-workflows.json")
    if problems:
        raise ValueError(f"{package.name}: released workflows:\n  " + "\n  ".join(sorted(problems)))
    print(f"check-defaults: {package.name} keeps every released workflow in {len(released)} lists")


def check_workflow_bindings(package):
    """A project starts work only through a workflow an entity type binds, so each workflow
    the defaults or a service name needs a binding. Older bindings stay for running work."""
    catalog = package / "catalog"
    defaults = json.loads((catalog / "defaults.json").read_text())
    manifest = json.loads((catalog / "manifest.json").read_text())
    published = set()
    for relative in manifest["types"]["workflow"]:
        source = json.loads((catalog / relative).read_text())
        published.add(f"{source['identity']}:{source['revision']}")
    bound = {reference for kind in entity_types(package).values() for reference in kind.get("workflows") or {}}
    named = {key: defaults[key] for key in ("workflow_ref", "task_workflow_ref") if key in defaults}

    def walk(value, place):
        if isinstance(value, dict):
            for key, child in value.items():
                if key == "workflow_ref":
                    named[f"{place}/{key}"] = child
                elif key == "workflows":
                    named.update({f"{place}/{key}/{i}": ref for i, ref in enumerate(child)})
                else:
                    walk(child, f"{place}/{key}")
        elif isinstance(value, list):
            for index, child in enumerate(value):
                walk(child, f"{place}/{index}")

    for path in sorted(package.glob("services/*/service.json")):
        walk(json.loads(path.read_text()), path.relative_to(package).as_posix())
    problems = [f"{place} names {reference}, which no entity type binds"
                for place, reference in named.items() if reference not in bound]
    problems += [f"an entity type binds unpublished {reference}" for reference in bound - published]
    if problems:
        raise ValueError(f"{package.name}: workflow bindings:\n  " + "\n  ".join(sorted(problems)))
    print(f"check-defaults: {package.name} binds the {len(set(named.values()))} workflows it starts")


def check_neutral(root):
    """Shared concepts guide every business. Words of an acceptance sample belong
    in that request's signed contract, never in what all agents and packages read."""
    terms = json.loads((root / "tests/fixtures/acceptance-sample-terms.json").read_text())["terms"]
    files = [p for d in ("kernel", "sdk/domain/rules", "sdk/domain/templates", "sdk/domain/lib")
             for p in (root / d).rglob("*") if p.suffix in (".json", ".md", ".mjs", ".py")]
    for package in ("domain-onboarding", "software-development"):
        # Superseded revisions stay readable for old runs and guide no new one.
        catalog, latest = root / "plugins" / package / "catalog", {}
        for path in catalog.rglob("*.json"):
            record = json.loads(path.read_text())
            if isinstance(record, dict) and "identity" in record:
                if record["revision"] > latest.get(record["identity"], (0,))[0]:
                    latest[record["identity"]] = (record["revision"], path, record)
        for _, path, record in latest.values():
            files.append(path)
            if body := (record.get("data") or {}).get("body_file"):
                files.append(path.parent / body)
    hits = [f"{p.relative_to(root)}: {term}" for p in files if "node_modules" not in p.parts
            for text in [p.read_text(errors="ignore").lower()] for term in terms if term.lower() in text]
    if hits:
        raise ValueError("acceptance sample wording in shared content:\n  " + "\n  ".join(sorted(hits)))
    print(f"check-defaults: {len(files)} shared files carry no acceptance sample wording")


def check_catalog(directory, dependencies, domain=None):
    manifest = json.loads((directory / "manifest.json").read_text())
    owned = {"manifest.json", manifest["defaults"]}
    identity_types = {}
    revisions = set()
    sources = []
    guidance = {}
    for kind, paths in manifest["types"].items():
        for relative in paths:
            path = directory / relative
            source = json.loads(path.read_text())
            identity = source["identity"]
            revision = (identity, source["revision"])
            if (source["type"] != kind or source["scope"] != "global"
                    or identity_types.get(identity, kind) != kind or revision in revisions):
                raise ValueError(f"{path}: unexpected type, scope or duplicate revision")
            if domain and not identity.startswith(f"{domain}."):
                raise ValueError(f"{path}: source identity is outside {domain}")
            if "delivery_policy" in source["data"]:
                raise ValueError(f"{path}: use explicit operation_evidence")
            identity_types[identity] = kind
            revisions.add(revision)
            owned.add(relative)
            sources.append(source)
            if kind == "skill" and "body" in source["data"]:
                guidance[f"{identity}:{source['revision']}"] = source["data"]["body"]
            for key, value in source["data"].items():
                if key.endswith("_file"):
                    body = path.parent / value
                    text = body.read_text()
                    if kind == "skill" and key == "body_file":
                        guidance[f"{identity}:{source['revision']}"] = text
                    owned.add(body.relative_to(directory).as_posix())

    references = dependencies | {f"{s['identity']}:{s['revision']}" for s in sources}

    def resolve(reference, owner):
        if reference not in references:
            raise ValueError(f"{owner} references unpublished revision {reference!r}")

    for source in sources:
        for field in REFERENCE_FIELDS:
            value = source.get(field, [])
            for reference in [value] if isinstance(value, str) else value:
                resolve(reference, source["identity"])

    archived = set(manifest.get("archived_sources", []))
    check_agent_matrix(sources, archived)
    check_role_coverage(sources, archived, COVERAGE, guidance, tool_names(ROOT.parent))
    defaults = json.loads((directory / manifest["defaults"]).read_text())
    for key, value in defaults.items():
        if key.endswith("_ref"):
            resolve(value, key)
    for role, agent in defaults.get("role_agent_bindings", {}).items():
        resolve(role, "default role")
        resolve(agent, f"default agent for {role}")

    # The stored usage index is checked by configuration_usage.py, against the SDK's
    # implementation of the algorithm.
    if index := manifest.get("usage_index"):
        owned.add(index)
    for relative in sum(manifest["types"].values(), []):
        source = json.loads((directory / relative).read_text())
        # A _file body lives next to its source, possibly outside the catalog directory;
        # such a file is owned at the package level, which the caller has already accepted.
        for field, value in source["data"].items():
            if field.endswith("_file"):
                try:
                    owned.add(
                        (directory / relative).parent.joinpath(value).resolve().relative_to(directory).as_posix()
                    )
                except ValueError:
                    pass
    orphans = sorted(path.relative_to(directory).as_posix() for path in directory.rglob("*")
                     if path.is_file() and path.name != ".DS_Store" and path.relative_to(directory).as_posix() not in owned)
    if orphans:
        raise ValueError(f"{directory}: unowned files: {orphans}")

    print(f"check-defaults: {manifest['bundle_version']} — {len(sources)} sources")
    return references


if __name__ == "__main__":
    try:
        core = check_catalog(ROOT.parent / "kernel/core", set())
        engineering = check_catalog(ROOT.parent / "kernel/engineering", set())
        check_released_kernel(core, RELEASED["kernel"])
        check_page_references(ROOT.parent, core | engineering)
        check_catalog(ROOT / "software-development/catalog", core | engineering, "software-development")
        check_catalog(ROOT / "domain-onboarding/catalog", core | engineering, "domain-onboarding")
        skeletons, blocks = script("scripts/check/plan-skeletons.py"), script("scripts/release/skill-blocks.py")
        for package in ("software-development", "domain-onboarding"):
            check_workflow_bindings(ROOT / package)
            check_released_workflows(ROOT / package, RELEASED["packages"][package])
            skeletons.check(ROOT.parent, package)
        blocks.check(ROOT.parent)
        check_neutral(ROOT.parent)
    except (OSError, KeyError, ValueError) as error:
        raise SystemExit(f"check-defaults: {error}") from error
