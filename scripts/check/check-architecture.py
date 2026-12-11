#!/usr/bin/env python3
"""Check production layer edges and the boundaries most prone to regressions."""
import json
from pathlib import Path
import re
import subprocess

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
KNOWN_DOMAIN_REFERENCES = {}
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
OUT_OF_LINE_MODULE = re.compile(r'\bmod\s+(\w+)\s*;')
ATTRIBUTE_ABOVE = re.compile(r'\s*#\[([^\]]*)\]\s*$')
PATH_ATTRIBUTE = re.compile(r'path\s*=\s*"([^"]+)"')


def layer_errors(root: Path) -> list[str]:
    metadata = json.loads(subprocess.check_output(
        ['cargo', 'metadata', '--no-deps', '--format-version', '1', '--locked'], cwd=root))
    errors = []
    test_only = test_only_modules(kernel_sources(root / 'crates'))
    for package in metadata['packages']:
        for dependency in package['dependencies']:
            if dependency['name'] in RANKS and RANKS[dependency['name']] > RANKS[package['name']]:
                errors.append(f"{package['name']} -> {dependency['name']} ({dependency['kind'] or 'normal'})")
    for path in (root / 'crates/domain/src').rglob('*.rs'):
        if path.resolve() in test_only:
            continue
        source = path.read_text().split('#[cfg(test)]')[0]
        if re.search(r'std::(?:fs|process|env|time|thread|sync)::|uuid::|rand::|tokio::|devdesk_(?:core|adapters|engineering|host)::', source):
            errors.append(f'{path.relative_to(root)} accesses the environment or an outer layer')
    core_build = root / 'crates/core/build.rs'
    if core_build.exists():
        errors.append('core has a product build script')
    for path in (root / 'crates/adapters/src').rglob('*.rs'):
        if path.resolve() in test_only:
            continue
        source = path.read_text().split('#[cfg(test)]')[0]
        if re.search(r'\bPath(?:Buf)?::(?:new|from)\(\s*env!\(\s*"CARGO_MANIFEST_DIR"', source):
            errors.append(f'{path.relative_to(root)} looks up runtime assets in the build checkout')
        if re.search(r'\b(?:compile_workflow_sources|render_source_task)\s*\(', source):
            errors.append(f'{path.relative_to(root)} compiles/renders application state')
    for path in (root / 'crates/host/src').rglob('*.rs'):
        if path.resolve() in test_only or path.name.endswith('_tests.rs'):
            continue
        source = path.read_text().split('#[cfg(test)]\nmod tests')[0]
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


def module_declarations(text: str):
    """Yield (path attribute, module name, declared under cfg(test)) for out-of-line modules."""
    for match in OUT_OF_LINE_MODULE.finditer(text):
        attributes = []
        head = text[:match.start()]
        while found := ATTRIBUTE_ABOVE.search(head):
            attributes.append(found.group(1))
            head = head[:found.start()]
        path_attribute = next(
            (found.group(1) for attribute in attributes
             if (found := PATH_ATTRIBUTE.fullmatch(attribute))), None)
        is_test = any(
            a.replace(' ', '') == 'cfg(test)'
            or a.replace(' ', '').startswith('cfg(all(test,')
            for a in attributes
        )
        yield path_attribute, match.group(1), is_test


def module_file(parent: Path, path_attribute, name: str):
    if path_attribute:
        return (parent.parent / path_attribute).resolve()
    base = parent.parent if parent.name in {'mod.rs', 'main.rs', 'lib.rs'} else parent.parent / parent.stem
    for candidate in (base / f'{name}.rs', base / name / 'mod.rs'):
        if candidate.exists():
            return candidate.resolve()
    return None


def test_only_modules(sources) -> set[Path]:
    """Files the kernel compiles only under cfg(test), reached through out-of-line modules."""
    known = set(sources)
    test_only = set()
    while True:
        found = set()
        for path in sources:
            if path.suffix != '.rs':
                continue
            for path_attribute, name, is_test in module_declarations(path.read_text()):
                if not (is_test or path in test_only):
                    continue
                target = module_file(path, path_attribute, name)
                if target in known:
                    found.add(target)
        if found <= test_only:
            return test_only
        test_only |= found


def kernel_domain_errors(root: Path) -> list[str]:
    crates, plugins = root / 'crates', root / 'plugins'
    sources = kernel_sources(crates)
    test_only = test_only_modules(sources)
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
        if path in test_only:
            continue
        location = path.relative_to(root).as_posix()
        production = path.read_text().split('#[cfg(test)]')[0]
        allowed = KNOWN_DOMAIN_REFERENCES.get(location, (None, ()))[1]
        for label, pattern, loader_allowed in rules:
            if pattern is None or (path in loaders and loader_allowed):
                continue
            hits = list(pattern.finditer(production))
            if not hits:
                continue
            if label in allowed:
                covered.add((location, label))
                continue
            errors.extend(
                f'{location}:{production.count(chr(10), 0, hit.start()) + 1} {label}'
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


def engineering_vocabulary_errors(root: Path) -> list[str]:
    """Ratchet guard: kernel crates must have zero engineering vocabulary in production code."""
    errors = []
    test_only = test_only_modules(kernel_sources(root / 'crates'))
    for rel_dir in KERNEL_VOCAB_CRATES:
        for path in sorted((root / rel_dir).rglob('*.rs')):
            if path.resolve() in test_only:
                continue
            location = path.relative_to(root).as_posix()
            production = path.read_text().split('#[cfg(test)]')[0]
            sanitized = EXTERNAL_ACP_DISALLOWED.sub('"disallowedTools":[]', production)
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


CFG_TEST_SPLIT = re.compile(r'#\[cfg\((?:test|all\(test\b[^)]*\))\)')


def strip_cfg_test(text: str) -> str:
    return CFG_TEST_SPLIT.split(text, maxsplit=1)[0]


def deep_engineering_counts(root: Path) -> dict[str, int]:
    """Count deep engineering leaks in production kernel sources (domain/core/adapters/host)."""
    test_only = test_only_modules(kernel_sources(root / 'crates'))
    counts: dict[str, int] = {}
    for rel_dir in RATCHET_CRATES:
        for path in sorted((root / rel_dir).rglob('*.rs')):
            if path.resolve() in test_only or path.name.endswith('_tests.rs'):
                continue
            location = path.relative_to(root).as_posix()
            production = strip_cfg_test(path.read_text())
            sanitized = EXTERNAL_ACP_DISALLOWED.sub('"disallowedTools":[]', production)
            if location == 'crates/adapters/src/storage/schema_migration/mod.rs':
                # Name the retired file only to fail closed and route to archival export.
                sanitized = re.sub(r'root\s*\.join\("engineering\.sqlite3"\)', '', sanitized, count=1)
            hits = len(DEEP_ENGINEERING_VOCABULARY.findall(sanitized))
            if hits:
                counts[location] = hits
    return counts


def engineering_ratchet_errors(root: Path) -> tuple[list[str], int, int]:
    """Ratchet guard: engineering debt in kernel crates may only decrease, never increase."""
    actual = deep_engineering_counts(root)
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
                f'{location}: deep engineering debt decreased ({allowed} -> {count}); '
                f'run `python3 scripts/check/check-architecture.py --tighten-ratchet`'
            )
    return errors, len(actual), sum(actual.values())


def extension_storage_errors(root: Path) -> list[str]:
    forbidden = re.compile(r"\brepository_operations\b|\brepository_worktrees\b|CREATE TABLE heads\b|SchedulingStage::Repositories|one\(self\.store\.as_ref\(\), \"head\"")
    paths = [root / 'sql/project/schema.sql']
    for directory in RATCHET_CRATES:
        paths.extend((root / directory).rglob('*.rs'))
    errors = []
    for path in paths:
        for line, source in enumerate(path.read_text().splitlines(), 1):
            if forbidden.search(source):
                errors.append(f'{path.relative_to(root)}:{line}: retired project storage contract')
    return errors


def main() -> None:
    import sys
    if '--tighten-ratchet' in sys.argv[1:]:
        actual = deep_engineering_counts(ROOT)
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
        return
    ratchet_errs, debt_files, debt_hits = engineering_ratchet_errors(ROOT)
    errors = (
        layer_errors(ROOT)
        + kernel_domain_errors(ROOT)
        + engineering_vocabulary_errors(ROOT)
        + extension_storage_errors(ROOT)
        + ratchet_errs
    )
    if errors:
        raise SystemExit('\n'.join(errors))
    print(f'architecture: OK — layer dependencies, pure domain, resource boundary, '
          f'application authority, kernel/domain boundary, engineering vocabulary (0 hits), '
          f'deep engineering debt ratchet ({debt_files} files / {debt_hits} hits)')


if __name__ == '__main__':
    main()
