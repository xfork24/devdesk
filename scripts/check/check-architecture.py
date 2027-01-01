#!/usr/bin/env python3
"""Check production layer edges and the boundaries most prone to regressions."""
from collections import Counter
import json
from pathlib import Path
import re
import subprocess

from rust_production import ProductionSources, tokens

ROOT = Path(__file__).resolve().parents[2]
RANKS = {
    'devdesk-domain': 0,
    'devdesk-spi': 1,
    'devdesk-core': 2,
    'devdesk-engineering': 3,
    'devdesk-adapters': 3,
    'devdesk-engineering-adapters': 4,
    'devdesk-host': 5,
}
KERNEL_SOURCE_SUFFIXES = {'.rs', '.toml', '.mjs', '.json'}
# Kernel code that still names a domain package or a retired factory identity. Each entry
# is the reason it exists and the rules it is allowed to trip. The list must match exactly:
# a new reference fails, and so does an entry whose code is gone. It is empty today.
# Known, reviewed exceptions: path -> (reason, labels). Remove an entry once the reference is gone.
KNOWN_DOMAIN_REFERENCES: dict = {}
# The build scripts embedding core/extension bundles are the only kernel code that name `kernel/`.
FACTORY_BUNDLE_LOADERS = {'crates/adapters/build.rs', 'crates/engineering/build.rs'}
# Source types the factory bundle no longer publishes. A literal naming one of their old
# factory identities is a leftover of the monolith catalog, not of a kernel definition.
BUSINESS_TYPES = {
    'role': 'builtin-role-', 'skill': 'builtin-skill-', 'spec': 'builtin-spec-',
    'standard': 'builtin-standard-', 'workflow': 'builtin-workflow-',
    'delivery_type': 'builtin-delivery-', 'capability': 'builtin-capability-',
    'agent': 'builtin-agent-',
}
def layer_errors(root: Path, production) -> list[str]:
    metadata = json.loads(subprocess.check_output(
        ['cargo', 'metadata', '--no-deps', '--format-version', '1', '--locked'], cwd=root))
    errors = []
    for package in metadata['packages']:
        for dependency in package['dependencies']:
            if dependency['name'] in RANKS and RANKS[dependency['name']] > RANKS[package['name']]:
                errors.append(f"{package['name']} -> {dependency['name']} ({dependency['kind'] or 'normal'})")
    for path in (root / 'crates/domain/src').rglob('*.rs'):
        source = production.text(path)
        if re.search(r'std::(?:fs|process|env|time|thread|sync)::|uuid::|rand::|tokio::|devdesk_(?:core|adapters|engineering|host)::', source):
            errors.append(f'{path.relative_to(root)} accesses the environment or an outer layer')
    core_build = root / 'crates/core/build.rs'
    if core_build.exists():
        errors.append('core has a product build script')
    for path in (root / 'crates/adapters/src').rglob('*.rs'):
        source = production.text(path)
        if re.search(r'\bPath(?:Buf)?::(?:new|from)\(\s*env!\(\s*"CARGO_MANIFEST_DIR"', source):
            errors.append(f'{path.relative_to(root)} looks up runtime assets in the build checkout')
        if re.search(r'\b(?:compile_workflow_sources|render_source_task)\s*\(', source):
            errors.append(f'{path.relative_to(root)} compiles/renders application state')
    for path in (root / 'crates/host/src').rglob('*.rs'):
        source = production.text(path)
        if re.search(r'\.(?:governance|snapshots|events|documents)\.push\(', source):
            errors.append(f'{path.relative_to(root)} directly mutates business state')
    return errors


def kernel_sources(crates: Path) -> list[Path]:
    """Production sources of the kernel crates. Integration tests are not production."""
    sources = []
    for path in crates.rglob('*'):
        if not path.is_file() or path.suffix not in KERNEL_SOURCE_SUFFIXES:
            continue
        if path.relative_to(crates).parts[1:2] == ('tests',):
            continue
        sources.append(path.resolve())
    return sorted(sources)


def kernel_domain_errors(root: Path, sources, production) -> list[str]:
    plugins = root / 'plugins'
    domains = sorted(p.name for p in plugins.iterdir() if p.is_dir())
    factory = json.loads((root / 'kernel/core/manifest.json').read_text())
    retired = [
        prefix for kind, prefix in BUSINESS_TYPES.items()
        if not any(Path(source).name.startswith(prefix) for source in factory['types'].get(kind, []))
    ]
    alternation = '|'.join(map(re.escape, domains))
    rules = [
        ('references a domain package path',
         re.compile(rf'plugins/(?:{alternation})\b') if domains else None, False),
        ('names a domain package namespace',
         re.compile(rf'"(?:{alternation})(?:[."])') if domains else None, False),
        ('names the factory directory', re.compile(r'\.\./kernel"|kernel/(?:core|engineering)[/"]'), True),
        ('names a retired factory identity',
         re.compile('|'.join(map(re.escape, retired))) if retired else None, False),
    ]
    loaders = {(root / p).resolve() for p in FACTORY_BUNDLE_LOADERS}
    errors, covered = [], set()
    for path in sources:
        location = path.relative_to(root).as_posix()
        source = production.text(path)
        allowed = KNOWN_DOMAIN_REFERENCES.get(location, (None, ()))[1]
        for label, pattern, loader_allowed in rules:
            if pattern is None or (path in loaders and loader_allowed):
                continue
            hits = list(pattern.finditer(source))
            if not hits:
                continue
            if label in allowed:
                covered.add((location, label))
                continue
            errors.extend(
                f'{location}:{source.count(chr(10), 0, hit.start()) + 1} {label}'
                for hit in hits)
    expected = {(path, label) for path, (_, labels) in KNOWN_DOMAIN_REFERENCES.items() for label in labels}
    errors.extend(f'known domain reference is stale: {path} ({label})'
                  for path, label in sorted(expected - covered))
    return errors


ENGINEERING_VOCABULARY = re.compile(
    r'\bFeature(?:Brief|Detail|Snapshot)?\b'
    r'|\bTask(?:Brief|Detail)?\b'
    r'|\bGitContext\b'
    r'|\bPullRequest(?:Request|Receipt|Creation|MergeRequest|MergeCandidate)?\b'
    r'|\bWorktree(?:Kind)?\b'
    r'|\bTestRecipe\b'
    r'|\bProjectTestConfiguration\b'
    r'|\bfeature_branches\b'
    r'|engineering\.git'
    r'|engineering\.tests'
    r'|"\.git"'
)
KERNEL_VOCAB_CRATES = ('crates/domain/src', 'crates/core/src', 'crates/adapters/src')
# External Harness ACP protocol tool-list literal ("Task" is Claude Code's built-in tool name).
EXTERNAL_ACP_DISALLOWED = re.compile(r'"disallowedTools"\s*:\s*\[[^\]]*\]')


def engineering_vocabulary_errors(root: Path, production) -> list[str]:
    """Ratchet guard: kernel crates must have zero engineering vocabulary in production code."""
    errors = []
    for rel_dir in KERNEL_VOCAB_CRATES:
        for path in sorted((root / rel_dir).rglob('*.rs')):
            location = path.relative_to(root).as_posix()
            source = production.text(path)
            sanitized = EXTERNAL_ACP_DISALLOWED.sub('"disallowedTools":[]', source)
            for hit in ENGINEERING_VOCABULARY.finditer(sanitized):
                line = sanitized.count('\n', 0, hit.start()) + 1
                errors.append(
                    f'{location}:{line} contains engineering vocabulary: {hit.group(0)!r}'
                )
    return errors


DEEP_ENGINEERING_VOCABULARY = re.compile(
    r'\bGitHub\w*\b'
    r'|\bPullRequests?\b'
    r'|\bEngineeringState\b'
    r'|\bEngineeringStore\b'
    r'|\bGitHead\b'
    r'|\bTestRunner\b'
    r'|\bTestInterface\b'
    r'|\bRepositoryWorktree\b'
    r'|\bRepositoryAction\b'
    r'|\bRepositoryOperation\b'
    r'|\bworktree\b'
    r'|"git\.'
    r'|"tests\.'
    r'|"github\.'
    r'|"engineering\.'
    r'|engineering\.sqlite3'
    r'|git_snapshot'
    r'|github_projects'
    r'|engineering_bundle'
    r'|engineering-tool-'
    r'|test_configuration'
    r'|verification_configuration'
    r'|pull_request_url'
    r'|pull_request_number'
    r'|WorkflowDeliverySummary'
    r'|publish-base'
    r'|publish-candidate'
    r'|publish-pr'
    r'|git\.delivery\.merge',
    re.IGNORECASE,
)
RATCHET_CRATES = (
    'crates/domain/src',
    'crates/spi/src',
    'crates/core/src',
    'crates/adapters/src',
    'crates/host/src',
)
RATCHET_PATH = Path(__file__).resolve().with_name('engineering-debt-ratchet.json')


def deep_engineering_counts(root: Path, production) -> dict[str, int]:
    """Count deep engineering leaks in production kernel sources (domain/core/adapters/host)."""
    counts: dict[str, int] = {}
    for rel_dir in RATCHET_CRATES:
        for path in sorted((root / rel_dir).rglob('*.rs')):
            location = path.relative_to(root).as_posix()
            source = production.text(path)
            sanitized = EXTERNAL_ACP_DISALLOWED.sub('"disallowedTools":[]', source)
            if location == 'crates/adapters/src/storage/schema_migration/mod.rs':
                # Name the retired file only to fail closed and route to archival export.
                sanitized = re.sub(r'root\s*\.join\("engineering\.sqlite3"\)', '', sanitized, count=1)
            hits = len(DEEP_ENGINEERING_VOCABULARY.findall(sanitized))
            if hits:
                counts[location] = hits
    return counts


def engineering_ratchet_errors(root: Path, production) -> tuple[list[str], int, int]:
    """Ratchet guard: engineering debt in kernel crates may only decrease, never increase."""
    actual = deep_engineering_counts(root, production)
    if not RATCHET_PATH.exists():
        return [f'missing ratchet baseline: {RATCHET_PATH.relative_to(root)}'], len(actual), sum(actual.values())
    baseline: dict[str, int] = json.loads(RATCHET_PATH.read_text())
    errors = []
    for location, count in sorted(actual.items()):
        allowed = baseline.get(location, 0)
        if count > allowed:
            errors.append(
                f'{location}: deep engineering debt increased ({allowed} -> {count})'
            )
    for location, allowed in sorted(baseline.items()):
        count = actual.get(location, 0)
        if count < allowed:
            errors.append(
                f'{location}: deep engineering debt decreased ({allowed} -> {count})'
            )
    return errors, len(actual), sum(actual.values())


# Wide ratchet: the deep rule above only knows type and tool names. Engineering concepts
# also leak through prose, prompts, flag names, persisted keys and non-Rust assets. This
# rule counts them per file against its own baseline, which may only go down. Legitimate
# neutral uses (Git-URL skill import, the cargo-git cache) simply stay in the baseline.
WIDE_ENGINEERING_VOCABULARY = re.compile(
    r'\bgit\b'
    r'|\brebas\w*'
    r'|\bmainline\b'
    r'|\bworktrees?\b'
    r'|\bpull[ _-]?requests?\b'
    r'|(?-i:\bPR\b)'
    r'|\btest_report\w*'
    r'|\btest_recovery\w*'
    r'|\bsupports_test_recovery\b'
    r'|\bevaluates_external_test_failure\b'
    r'|\bindependent_red\w*'
    r'|\bDelivery(?:Open|Merge)\b'
    r'|\bSourcePublication\b'
    r'|\bsource_publication\w*'
    r'|\bcandidate_regression\b'
    r'|\bstale_target\b'
    r'|\brepositor(?:y|ies)\b'
    r'|仓库|分支|变基|合并回归',
    re.IGNORECASE,
)
# Neutral uses of a word the wide rule watches. Each entry is `path -> (reason, line regex)`;
# only hits on a matching line are ignored, so the rest of the file stays counted. An entry
# that matches nothing is stale and fails, so the list cannot rot.
WIDE_BENIGN_USES: dict = {
    'crates/adapters/src/integrations/integrations.rs': (
        'importing a skill from a public Git URL is a neutral source importer',
        re.compile(r'(?i)\bgit\b|repository code|Git '),
    ),
    'crates/adapters/src/harness/docker.rs': (
        'the shared cargo-git download cache is a build-tool mount, not a delivery concept',
        re.compile(r'cargo_git|cargo-git|cargo/git|cargo\.join\("git"\)'),
    ),
    'crates/adapters/src/domain_packages/worker.rs': (
        'a container registry repository name',
        re.compile(r'repository name'),
    ),
    'crates/adapters/src/domain_packages/project_scope.rs': (
        'the address a package declares for its own source, compared and never opened',
        re.compile(r'project_repository|source\["repository"\]|The repository the package'),
    ),
    'crates/host/src/workspace/source_projects.rs': (
        'finds the project that holds a declared source by its address, no delivery concept',
        re.compile(r'(?i)repositor|仓库|git@|"\.git"'),
    ),
    'crates/host/src/assistant/improvement.rs': (
        'names the source project of a finding to the operator',
        re.compile(r'源码项目由平台按仓库确定|"repository":source'),
    ),
    'crates/domain/src/workflow/paired_evaluation.rs': (
        'generic baseline-versus-candidate rejection reason of paired evaluation',
        re.compile(r'candidate_regression'),
    ),
    'crates/core/src/integration/integrations.rs': (
        '"rebase" as an ordinary verb about callback receipts',
        re.compile(r'rebase the callback'),
    ),
    'kernel/core/sandboxes/builtin-sandbox-docker-v4.json': (
        'the git system package the domain SDK calls (project-files.mjs: ls-files, rev-parse)',
        re.compile(r'^\s*"git",?$'),
    ),
    'kernel/core/sandboxes/builtin-sandbox-docker-v5.json': (
        'the git system package the domain SDK calls (project-files.mjs: ls-files, rev-parse)',
        re.compile(r'^\s*"git",?$'),
    ),
    'crates/core/src/integration/integration_operations.rs': (
        '"rebasing" as an ordinary verb about callback receipts',
        re.compile(r'rebasing the callback'),
    ),
}
WIDE_RATCHET_PATH = Path(__file__).resolve().with_name('engineering-wide-ratchet.json')
WIDE_JSON_ASSETS = (
    'kernel/core',
    'schemas',
    'crates/spi/src/rpc_contracts.json',
)


def wide_hits(source: str, benign=None) -> tuple[int, int]:
    """Count wide-vocabulary hits outside benign lines; also return how many were excused."""
    lines = source.splitlines()
    counted = excused = 0
    for match in WIDE_ENGINEERING_VOCABULARY.finditer(source):
        line = lines[source.count('\n', 0, match.start())] if lines else ''
        if benign is not None and benign.search(line):
            excused += 1
        else:
            counted += 1
    return counted, excused


def wide_benign_errors(root: Path, production) -> list[str]:
    """Every benign-use entry must still excuse something, or it is stale."""
    errors = []
    for location, (_, benign) in sorted(WIDE_BENIGN_USES.items()):
        path = root / location
        if not path.is_file() or wide_hits(production.text(path), benign)[1] == 0:
            errors.append(f'benign wide-vocabulary entry is stale: {location}')
    return errors


def wide_engineering_counts(root: Path, production) -> dict[str, int]:
    """Count wide engineering vocabulary in kernel production sources and neutral JSON assets."""
    counts: dict[str, int] = {}
    for rel_dir in RATCHET_CRATES:
        for path in sorted((root / rel_dir).rglob('*.rs')):
            location = path.relative_to(root).as_posix()
            benign = WIDE_BENIGN_USES.get(location, (None, None))[1]
            hits = wide_hits(production.text(path), benign)[0]
            if hits:
                counts[location] = hits
    for rel in WIDE_JSON_ASSETS:
        target = root / rel
        paths = sorted(target.rglob('*.json')) if target.is_dir() else [target]
        for path in paths:
            if not path.is_file():
                continue
            location = path.relative_to(root).as_posix()
            benign = WIDE_BENIGN_USES.get(location, (None, None))[1]
            hits = wide_hits(path.read_text(encoding='utf-8'), benign)[0]
            if hits:
                counts[location] = hits
    return counts


def wide_ratchet_errors(root: Path, production) -> tuple[list[str], int, int]:
    """Ratchet guard: wide engineering vocabulary in the neutral layers may only decrease."""
    actual = wide_engineering_counts(root, production)
    if not WIDE_RATCHET_PATH.exists():
        return ([f'missing ratchet baseline: {WIDE_RATCHET_PATH.relative_to(root)}'],
                len(actual), sum(actual.values()))
    baseline: dict[str, int] = json.loads(WIDE_RATCHET_PATH.read_text())
    errors = []
    for location, count in sorted(actual.items()):
        allowed = baseline.get(location, 0)
        if count > allowed:
            errors.append(f'{location}: wide engineering vocabulary increased ({allowed} -> {count})')
    for location, allowed in sorted(baseline.items()):
        count = actual.get(location, 0)
        if count < allowed:
            errors.append(
                f'{location}: wide engineering vocabulary decreased ({allowed} -> {count})'
            )
    return errors, len(actual), sum(actual.values())


# Production code of the neutral layers must not depend on an optional extension being present.
# The names that identify the engineering extension are read from its own tool records, so the
# list cannot drift from what it registers. A known entry is a reviewed exception that names the
# change that removes it; the list must match exactly, like KNOWN_DOMAIN_REFERENCES.
COUPLING_CRATES = ('crates/domain/src', 'crates/spi/src', 'crates/core/src', 'crates/adapters/src')
KNOWN_EXTENSION_COUPLING: dict = {
    'crates/domain/src/workflow/mod.rs': (
        'provenance check names the engineering snapshot tool; moves to a descriptor-declared role', 1),
    'crates/core/src/workflow/planning/auto_planning.rs': (
        'auto planning special-cases the merge tool; becomes descriptor field required_delivery_tools', 1),
}
EXTENSION_LOOKUP_ASSUMPTION = re.compile(
    r'registered_engine_extensions\(\)\s*(?:\.\s*(?:first|next|get|last)\b|\[\s*\d)'
    r'|\b(?:engine_extension_by_id|extension_for_group|extension_for_handler)\(\s*"'
)


def optional_extension_tool_names(root: Path) -> list[str]:
    names = set()
    for path in sorted((root / 'kernel/engineering/tools').glob('*.json')):
        record = json.loads(path.read_text())
        name = record.get('data', record).get('qualified_name')
        if name:
            names.add(name)
    return sorted(names)


def extension_coupling_errors(root: Path, production) -> list[str]:
    names = optional_extension_tool_names(root)
    named = re.compile('"(?:' + '|'.join(map(re.escape, names)) + ')"') if names else None
    errors, seen = [], {}
    for directory in COUPLING_CRATES:
        for path in sorted((root / directory).rglob('*.rs')):
            location = path.relative_to(root).as_posix()
            source = production.text(path)
            for match in EXTENSION_LOOKUP_ASSUMPTION.finditer(source):
                errors.append(f'{location}:{source.count(chr(10), 0, match.start()) + 1} '
                              f'assumes a particular extension is registered')
            hits = list(named.finditer(source)) if named else []
            if not hits:
                continue
            allowed = KNOWN_EXTENSION_COUPLING.get(location, (None, 0))[1]
            seen[location] = len(hits)
            if len(hits) != allowed:
                errors.extend(
                    f'{location}:{source.count(chr(10), 0, hit.start()) + 1} '
                    f'names a tool owned by an optional extension ({hit.group()})'
                    for hit in hits)
    errors.extend(f'known extension coupling is stale: {location}'
                  for location, (_, count) in sorted(KNOWN_EXTENSION_COUPLING.items())
                  if seen.get(location, 0) != count and location not in {e.split(':')[0] for e in errors})
    return errors


# The Host binary links built-in L1 crates in one place. Anywhere else, naming one would make a
# new L1 a change to unrelated Host modules.
COMPOSITION_ROOT = 'crates/host/src/composition.rs'
L1_CRATE_REFERENCE = re.compile(r'\bdevdesk_engineering\w*')


def composition_root_errors(root: Path, production) -> list[str]:
    errors = []
    for path in sorted((root / 'crates/host/src').rglob('*.rs')):
        location = path.relative_to(root).as_posix()
        if location == COMPOSITION_ROOT:
            continue
        source = production.text(path)
        errors.extend(
            f'{location}:{source.count(chr(10), 0, hit.start()) + 1} names an L1 crate outside {COMPOSITION_ROOT}'
            for hit in L1_CRATE_REFERENCE.finditer(source))
    return errors


# Generic delegation code (D5 of docs/plans/delegation-protocol-in-packages):
# it reaches one kind of delegation only through domains/protocol.rs hooks.
GENERIC_DELEGATION = (
    'crates/host/src/domains/delegation.rs',
    'crates/host/src/domains/delegation/service.rs',
    'crates/host/src/domains/protocol.rs',
)
PROTOCOL_DETAIL = re.compile(
    r'sdk\.domain-package|\bSERVICE_ENTRY\b|\bhandoff::(?!PROTOCOLS\b)|\brelease::'
    r'|package-(?:delivery|change|repair)|service_kinds\['
)


def delegation_protocol_errors(root: Path, production) -> list[str]:
    errors = []
    for location in GENERIC_DELEGATION:
        source = production.text(root / location)
        errors.extend(
            f'{location}:{source.count(chr(10), 0, hit.start()) + 1} names a delivery protocol detail '
            f'({hit.group(0)}); add a hook to domains/protocol.rs instead'
            for hit in PROTOCOL_DETAIL.finditer(source))
    return errors


def extension_storage_errors(root: Path, production) -> list[str]:
    forbidden = re.compile(r"\brepository_operations\b|\brepository_worktrees\b|CREATE TABLE heads\b|SchedulingStage::Repositories|one\(self\.store\.as_ref\(\), \"head\"")
    paths = [root / 'sql/project/schema.sql']
    for directory in RATCHET_CRATES:
        paths.extend((root / directory).rglob('*.rs'))
    errors = []
    for path in paths:
        for line, source in enumerate(production.text(path).splitlines(), 1):
            if forbidden.search(source):
                errors.append(f'{path.relative_to(root)}:{line}: retired project storage contract')
    return errors


LOCK_OWNERS = (
    'crates/host/src/main.rs',
    'crates/host/src/domains/sandbox.rs',
    'crates/adapters/src/domain_packages',
    'crates/core/src/runtime/runtime_callbacks.rs',
    'crates/core/src/session/conversation/conversation_runtime.rs',
)
LOCK_METHODS = {'lock', 'read', 'write', 'try_lock', 'try_read', 'try_write'}


def lock_unpack_counts(source):
    values = [value for value, _, _ in tokens(source)]
    results = Counter()
    for index in range(1, len(values) - 5):
        if (values[index] not in LOCK_METHODS or values[index - 1] != '.'
                or values[index + 1:index + 4] != ['(', ')', '.']
                or values[index + 4] not in {'unwrap', 'expect'}
                or values[index + 5] != '('):
            continue
        start = index - 1
        while start > 0 and values[start - 1].replace('_', '').isalnum():
            start -= 1
            if start == 0 or values[start - 1] != '.':
                break
            start -= 1
        results[''.join(values[start:index + 6])] += 1
    return results


def lock_unpack_errors(root, production):
    errors = []
    for owner in LOCK_OWNERS:
        target = root / owner
        paths = sorted(target.rglob('*.rs')) if target.is_dir() else [target]
        for path in paths:
            if not path.is_file():
                continue
            location = path.relative_to(root).as_posix()
            actual = lock_unpack_counts(production.text(path))
            errors.extend(f'{location}: unconditional lock acquisition: {expression}'
                          for expression in sorted(actual))
    return errors


# Exact authorities for new work. Historical tool revisions remain readable.
def agent_contract_errors(tools):
    errors = []
    for name, tool in tools.items():
        fields = tool.get("input_schema", {}).get("properties", {})
        if name == "spec.lint":
            if not {"delivery_ref", "value", "port", "text_edit"} <= fields.keys():
                errors.append("A1 spec.lint: missing scoped output or draft contract")
            continue
        item = fields.get("materials", {}).get("items", {})
        required = {tuple(sorted(option.get("required", []))) for option in item.get("oneOf", [])}
        if (item.get("additionalProperties") is not False
                or not {"ref", "material_id", "sha256"} <= item.get("properties", {}).keys()
                or required != {("ref",), ("material_id", "sha256")}
                or "regions" in item["properties"]):
            errors.append(f"A1 {name}: material identity must be a scoped handle or an exact pin")
    return errors


def agent_source_errors(location, source):
    """Production tokens only. Adapters and catalog initialization declare providers,
    but no scheduler may route work by naming one. Check calls, not prose in strings."""
    errors = []
    parts = list(tokens(source))
    compact = ''.join(word for word, _, _ in parts)
    if '/workflow/' in location or '/background/' in location:
        fixed = re.compile(r'builtin-(?:model-(?!catalog|provider)|harness-|(?:devdesk-)?(?:agent|capability)-[\w.-]+-(?:codex|claude-code|pi|dsh|mcode|opencode|zcode)-)[\w.-]+')
        for word, pos, _ in parts:
            if word.startswith(('"', 'r"','r#')) and fixed.search(word):
                errors.append(f"A3 {location}:{source.count(chr(10), 0, pos)+1}: concrete runtime ID in scheduling code")
        if re.search(r'HarnessProvider::(?:Pi|Codex|ClaudeCode|Dsh|Mcode|Opencode|Zcode)\b', compact):
            errors.append(f"A3 {location}: scheduler chooses a concrete provider")
    if location not in {'crates/core/src/application/ports.rs',
                        'crates/core/src/session/conversation/conversation_start.rs',
                        'crates/adapters/src/harness/routing.rs'}:
        for operation in ("open_session", "begin_session", "dispatch_turn"):
            if f".{operation}(" in compact:
                errors.append(f"A3 {location}: unregistered direct harness entry {operation}")
    # The guards have different responsibilities. Never infer a write guarantee from an offer.
    checks = {
        "execution/configured_runtime.rs": ("A1", ['"spec_lint_digest"', '"available_materials"', '"text_submissions"']),
        "execution/workflow_evaluation.rs": ("A1", ["resolve_step_outputs("]),
        "recovery/reconciliation/admission.rs": ("A1", ["resolve_step_outputs("]),
        "controller/possible_action_steps.rs": ("A2", ["self.covered.contains(&execution.node_id)"]),
        "workflow_authorization.rs": ("A2", ["segment_coverage(", '"workflow.step.accept"', '"already_delegated"']),
        "execution/platform_acceptance.rs": ("A2", ["segment_coverage(", "version(&coverage)"]),
        "approval/decision.rs": ("A2", ['"acceptance_owner"', 'segment_coverage(', 'version(&coverage)']),
        "improvement/triage.rs": ("A3", ["resolve_agent_with_runtime(", "check_background_session(", "require_read_only_review("]),
    }
    for suffix, (rule, required) in checks.items():
        if location != 'crates/core/src/workflow/' + suffix:
            continue
        if suffix.endswith("possible_action_steps.rs"):
            compact = compact.partition("fnaccepting(")[2].partition("fn")[0]
        for token in required:
            if token not in compact:
                errors.append(f"{rule} {location}: missing {token}")
    return errors


def diagnosis_supply_errors(records):
    """Compare supported pairs by their declared bindings, never by provider name."""
    admin, dedicated, errors = set(), set(), []
    for record in records:
        identity = record["identity"]
        pair = (record.get("harness_ref"), record.get("model_ref"))
        if identity == "builtin-devdesk-capability-administrator" or identity.startswith("builtin-devdesk-capability-administrator-"):
            admin.add(pair)
        if not identity.startswith("builtin-devdesk-capability-finding-diagnosis-"):
            continue
        dedicated.add(pair)
        tools = record.get("tools", [])
        readers = {"builtin-tool-configuration-catalog:2", "builtin-tool-configuration-read:2"}
        if (not readers.issubset(tools) or len(tools) != 3 or
                not any(re.fullmatch(r"builtin-tool-[a-z0-9-]+-native:\d+", t) for t in tools) or
                record.get("skills") != ["builtin-skill-agent-improvement:1", "builtin-skill-finding-diagnosis:3"]):
            errors.append(f"A3 {identity}: diagnosis must have only the dedicated skills and read-only tools")
    if not admin or admin != dedicated:
        errors.append(f"A3 kernel/core/capabilities: diagnosis pairs differ from administrator {admin ^ dedicated}")
    return errors


def agent_architecture_errors(root, sources, production):
    errors = []
    for path in sources:
        location = path.relative_to(root).as_posix()
        if path.suffix == ".rs" and '/src/' in location:
            errors.extend(agent_source_errors(location, production.text(path)))
    catalog = root / "kernel/core"
    manifest = json.loads((catalog / "manifest.json").read_text())
    errors.extend(diagnosis_supply_errors(json.loads((catalog / path).read_text())
                                          for path in manifest["types"]["capability"]))
    manager = (root / "scripts/release/skill-text/manager-loop.md").read_text()
    if not all(term in manager for term in ("acceptance_owner", "segment", "controller", "possible_actions")):
        errors.append("A2 scripts/release/skill-text/manager-loop.md: missing acceptance owner or fresh offer rule")
    records = [json.loads((catalog / path).read_text()) for path in manifest["types"]["tool"]]
    for identity in ("material-process", "material-inspect", "spec-lint"):
        choices = [r for r in records if r["identity"] == "builtin-tool-" + identity]
        if not choices:
            errors.append(f"A1 kernel/core/manifest.json: missing {identity}")
            continue
        record = max(choices, key=lambda item:item["revision"])
        errors.extend(f'{record["identity"]}:{record["revision"]} {e}'
                      for e in agent_contract_errors({record["data"]["qualified_name"]:record["data"]}))
    return errors


def main() -> None:
    import sys
    sources = kernel_sources(ROOT / 'crates')
    production = ProductionSources(sources)
    if '--tighten-ratchet' in sys.argv[1:]:
        actual = deep_engineering_counts(ROOT, production)
        if RATCHET_PATH.exists():
            baseline: dict[str, int] = json.loads(RATCHET_PATH.read_text())
            regressions = [
                f'{loc}: {baseline.get(loc, 0)} -> {cnt}'
                for loc, cnt in sorted(actual.items())
                if cnt > baseline.get(loc, 0)
            ]
            if regressions:
                raise SystemExit('cannot tighten ratchet while debt increased:\n' + '\n'.join(regressions))
        RATCHET_PATH.write_text(json.dumps(actual, indent=2, sort_keys=True) + '\n')
        print(f'ratchet tightened: {len(actual)} files, {sum(actual.values())} hits')
        wide = wide_engineering_counts(ROOT, production)
        if WIDE_RATCHET_PATH.exists():
            wide_baseline: dict[str, int] = json.loads(WIDE_RATCHET_PATH.read_text())
            wide_regressions = [
                f'{loc}: {wide_baseline.get(loc, 0)} -> {cnt}'
                for loc, cnt in sorted(wide.items())
                if cnt > wide_baseline.get(loc, 0)
            ]
            if wide_regressions:
                raise SystemExit(
                    'cannot tighten wide ratchet while vocabulary increased:\n' + '\n'.join(wide_regressions))
        WIDE_RATCHET_PATH.write_text(json.dumps(wide, indent=2, sort_keys=True) + '\n')
        print(f'wide ratchet tightened: {len(wide)} files, {sum(wide.values())} hits')
        return
    ratchet_errs, debt_files, debt_hits = engineering_ratchet_errors(ROOT, production)
    wide_errs, wide_files, wide_hits = wide_ratchet_errors(ROOT, production)
    errors = (
        layer_errors(ROOT, production)
        + kernel_domain_errors(ROOT, sources, production)
        + engineering_vocabulary_errors(ROOT, production)
        + extension_coupling_errors(ROOT, production)
        + composition_root_errors(ROOT, production)
        + delegation_protocol_errors(ROOT, production)
        + wide_benign_errors(ROOT, production)
        + extension_storage_errors(ROOT, production)
        + lock_unpack_errors(ROOT, production)
        + agent_architecture_errors(ROOT, sources, production)
        + ratchet_errs
        + wide_errs
    )
    if errors:
        # A lower count is progress, not a defect: report it once, apart from the real failures.
        improvements = [e for e in errors if ' decreased (' in e]
        failures = [e for e in errors if ' decreased (' not in e]
        message = list(failures)
        if improvements:
            message.append(
                f'{len(improvements)} baseline(s) can be tightened, which keeps the gain from '
                f'being lost again:\n  ' + '\n  '.join(improvements) +
                '\nrun once: ./scripts/check/check-architecture.sh --tighten-ratchet '
                'and commit the baseline files')
        raise SystemExit('\n'.join(message))
    print(f'architecture: OK — layer dependencies, pure domain, resource boundary, '
          f'application authority, kernel/domain boundary, engineering vocabulary (0 hits), no coupling to optional extensions, L1 crates linked only by the composition root, '
          f'lock recovery guard, deep engineering debt ratchet ({debt_files} files / {debt_hits} hits), '
          f'wide engineering vocabulary ratchet ({wide_files} files / {wide_hits} hits)')


if __name__ == '__main__':
    main()
