"""Count production code once per path in two Git trees, using the frozen Rust filter."""

import argparse
from importlib.util import module_from_spec, spec_from_file_location
import json
from pathlib import Path
import re
import subprocess
import tarfile
import tempfile

BASE = 'd102b68a6552ebb92c2911f07fd10d551d4e8213'
ROOT = Path(__file__).resolve().parents[2]
CODE = {'.ts', '.tsx', '.js', '.jsx', '.mjs', '.cjs', '.py'}
OTHER = {'.rs', '.sql', '.go', '.c', '.cc', '.cpp', '.swift', '.java', '.kt', '.sh', '.wasm',
         '.mts', '.cts', '.pyi', '.vue', '.svelte', '.rb', '.scala', '.lua', '.zig', '.cs'}
TEMPLATE_ASSETS = {
    '.devdesk/ci/sdk.tar.gz', '.devdesk/ci/sdk.tar.gz.sha256',
    '.github/workflows/devdesk.yml', '_gitignore', 'services/.gitkeep', 'shared/.gitkeep',
}


def git(*args):
    return subprocess.check_output(['git', *args], cwd=ROOT)


def product(path):
    crate_source = path.parts[0] == 'crates' and path.parts[2:3] == ('src',)
    if path.suffix == '.rs':
        return (crate_source or path == Path('scripts/rust/catalog_build.rs')
                or (path.parts[0] == 'crates' and len(path.parts) >= 3
                    and path.name == 'build.rs'))
    if path.suffix == '.sql':
        return path.parts[0] == 'sql' or crate_source
    if path in {
        Path('scripts/release/source-client.mjs'), Path('scripts/release/source-host.mjs'),
        Path('scripts/release/source-inspect.mjs'), Path('scripts/release/runtime-evidence.py'),
        Path('scripts/release/assistant_delivery.py'),
        Path('scripts/release/platform-release.mjs'), Path('scripts/release/domains.py'),
        Path('scripts/release/catalog-cascade.py'), Path('scripts/release/catalog-prune.py'),
        Path('scripts/release/skill-blocks.py'),
        Path('scripts/domain/list-services.py'),
    }:
        return True
    # Existing adapter helpers predate the frozen scope. Include the new
    # runtime entry points explicitly without moving the historical baseline.
    if path in {Path('crates/adapters/runtime/node-check.mjs'),
                Path('crates/adapters/runtime/turn-supervisor.mjs'),
                Path('permissions/backends/claude/hook.mjs')}:
        return True
    if path.parts[:2] == ('scripts', 'domain'):
        return path.suffix in CODE | {'.sh'}
    if path.parts[:2] == ('extensions', 'material-document'):
        return path.suffix in CODE | {'.sh'}
    if path.parts[0] == 'sdk' and path.suffix in {'.swift', '.sh'}:
        return True
    return path.suffix in CODE and re.match(
        r'^(web/src/|sdk/|plugins/[^/]+/(web/(src/|entry\.tsx$)|runtime/|(?:services|shared)/[^/]+/src/|[^/]+\.mjs$))',
        path.as_posix())


def check_scope(base, candidate, moves=()):
    for source, target in moves:
        if product(source) and not product(target):
            raise ValueError(f'implementation moved outside scope: {source} -> {target}')
    for path in sorted(candidate - base):
        if product(path):
            continue
        if path.parts[0] in {'tests', 'docs'} or path.parts[2:3] == ('tests',):
            continue
        if (path.parts[0] == 'plugins' and path.parts[2:3] in {('services',), ('shared',)}
                and path.parts[4:5] == ('tests',)):
            continue
        if (path.parts[:2] in {('scripts', 'quality'), ('scripts', 'check'), ('scripts', 'dev')}
                and path.suffix in {'.py', '.mjs', '.sh'}):
            continue
        if path.parts[:2] == ('.github', 'scripts') and path.suffix == '.cjs':
            continue
        if len(path.parts) == 3 and path.parts[0] == 'plugins' and path.name == 'build.py':
            continue
        if path == Path('sdk/domain/target/template/_gitignore'):
            continue
        if (path.parts[:4] == ('sdk', 'domain', 'templates', 'package-v3')
                and Path(*path.parts[4:]).as_posix() in TEMPLATE_ASSETS):
            continue
        if path.suffix.lower() not in CODE | OTHER:
            if path.parts[0] not in {'crates', 'sdk', 'web', 'plugins', 'sql'}:
                continue
            if path.suffix.lower() in {'.json', '.md', '.css', '.html', '.toml', '.svg', '.png', '.lock', '.txt'}:
                continue
        raise ValueError(f'new code outside measured roots, review scope: {path}')


def moved_paths(rev):
    diff = git('diff', '-z', '--name-status', '-M', '-C', '--diff-filter=RC', BASE, rev)
    items = iter(diff.rstrip(b'\0').split(b'\0'))
    for change in items:
        if change:
            yield Path(next(items).decode()), Path(next(items).decode())


def counted(expected, raw):
    actual = raw.keys() - {'SUM', 'header'}
    if actual != expected:
        raise ValueError(f'cloc coverage differs: {sorted(actual ^ expected)}')
    values = {name: raw[name]['code'] for name in sorted(actual)}
    if sum(values.values()) != raw['SUM']['code']:
        raise ValueError('cloc sum differs from file counts')
    return values


def measure(rev, parser):
    paths = {Path(item.decode()) for item in git('ls-tree', '-rz', '--name-only', rev).split(b'\0') if item}
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp).resolve()
        chosen = {p for p in paths if product(p)}
        with tempfile.TemporaryFile() as stream:
            subprocess.run(['git', 'archive', rev, '--', *sorted(chosen)],
                           cwd=ROOT, stdout=stream, check=True)
            stream.seek(0)
            with tarfile.open(fileobj=stream) as archive:
                archive.extractall(root, filter='data')
        rust = [root / p for p in sorted(chosen) if p.suffix == '.rs']
        for path in rust:
            path.write_text(re.sub(r'feature\s*=\s*"test-fixtures"', 'test', path.read_text()))
        sources = parser(rust)
        for path in rust:
            if path in sources.test_only:
                chosen.remove(path.relative_to(root))
            else:
                path.write_text(sources.text(path))
        expected = {p.as_posix() for p in chosen}
        raw = json.loads(subprocess.check_output([
            'cloc', '--json', '--by-file', '--skip-uniqueness', '--timeout=120',
            '--force-lang=JavaScript,mjs', '--force-lang=TypeScript,tsx', *sorted(expected),
        ], cwd=root))
        return paths, counted(expected, raw)


def compare(before, after):
    delta = {name: after.get(name, 0) - before.get(name, 0) for name in sorted(before.keys() | after.keys())}
    # Frozen historical baseline. Product retirement never counts as platform optimization.
    excluded = sum(min(0, change) for name, change in delta.items()
                   if name.startswith('plugins/ecommerce-outbound/'))
    return {'base_code': sum(before.values()), 'code': sum(after.values()),
            'excluded_deletions': -excluded, 'eligible_net_reduction': excluded - sum(delta.values()),
            'changed': {key: value for key, value in delta.items() if value}}


def require_same(before, after, location=''):
    """Compare projections without implicitly ignoring fields, order, duplicates or types."""
    if type(before) is type(after):
        if isinstance(before, dict):
            for key in sorted(before.keys() | after.keys()):
                if key not in before or key not in after:
                    raise ValueError(f'field added or removed at {location}/{key}')
                require_same(before[key], after[key], f'{location}/{key}')
            return
        if isinstance(before, list) and len(before) == len(after):
            for index, (left, right) in enumerate(zip(before, after)):
                require_same(left, right, f'{location}/{index}')
            return
        if not isinstance(before, list) and before == after:
            return
    raise ValueError(f'behavior changed at {location or "/"}')


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument('candidate', nargs='?', default='HEAD')
    cli.add_argument('--behavior', type=Path, nargs=2, action='append', default=[],
                     metavar=('BEFORE_JSON', 'AFTER_JSON'))
    args = cli.parse_args()
    for left, right in args.behavior:
        require_same(json.loads(left.read_text()), json.loads(right.read_text()))
    rev = git('rev-parse', '--verify', '--end-of-options', args.candidate + '^{commit}').decode().strip()
    version = subprocess.check_output(['cloc', '--version'], text=True).strip()
    if version != '2.10':
        raise ValueError(f'expected cloc 2.10, got {version}')
    with tempfile.TemporaryDirectory() as tmp:
        source = Path(tmp) / 'rust_production.py'
        source.write_bytes(git('show', BASE + ':scripts/check/rust_production.py'))
        spec = spec_from_file_location('frozen_parser', source)
        module = module_from_spec(spec)
        spec.loader.exec_module(module)
        base_paths, before = measure(BASE, module.ProductionSources)
        if (len(before), sum(before.values())) != (502, 193519):
            raise ValueError(f'baseline differs from 502 files / 193519 lines: {len(before)} / {sum(before.values())}')
        paths, after = measure(rev, module.ProductionSources)
    check_scope(base_paths, paths, moved_paths(rev))
    removed_tests = [str(p) for p in sorted(base_paths - paths) if 'tests' in p.parts]
    print(json.dumps({'base': BASE, 'candidate': rev, 'cloc': version, 'files': len(after),
                      'removed_test_paths': removed_tests, 'behavior_pairs': len(args.behavior),
                      **compare(before, after), 'counts': after}, indent=2))


if __name__ == '__main__':
    main()
