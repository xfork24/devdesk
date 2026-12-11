"""Measure production dependency direction and the pilot module inventory."""

from collections import Counter
import json
from pathlib import Path
import subprocess
import sys

from run import PLAN, ROOT, git, lookup, write_json

LAYERS = {
    'devdesk-domain': 'L0', 'devdesk-spi': 'L0', 'devdesk-core': 'L0',
    'devdesk-adapters': 'L0', 'devdesk-host': 'L0',
    'devdesk-engineering': 'L1', 'devdesk-engineering-adapters': 'L1',
}
HOST_FEATURE = 'builtin-engineering'
HOST = 'devdesk-host'


def invoke(*args):
    return subprocess.check_output(args, cwd=ROOT, text=True)


def cargo_dependencies():
    packages = json.loads(invoke('cargo', 'metadata', '--locked', '--no-deps', '--format-version', '1'))['packages']
    workspace = {item['name']: item for item in packages}
    violations = [f'unclassified Cargo crate {name}' for name in sorted(workspace.keys() ^ LAYERS.keys())]
    edges = []
    for package in packages:
        source = package['name']
        for dependency in package['dependencies']:
            target = dependency['name']
            if target not in workspace:
                continue
            kind = dependency['kind'] or 'normal'
            from_layer, to_layer = LAYERS.get(source), LAYERS.get(target)
            features = package['features']
            gates = {name for name, entries in features.items() if f'dep:{target}' in entries}
            composition = (source == HOST and from_layer == 'L0' and to_layer == 'L1'
                           and kind == 'normal' and dependency['optional'] and gates == {HOST_FEATURE})
            edge = {'source': source, 'target': target, 'from': from_layer, 'to': to_layer,
                    'kind': kind, 'composition': composition}
            edges.append(edge)
            if kind != 'dev' and from_layer == 'L0' and to_layer == 'L1' and not composition:
                violations.append(f'production dependency {source} -> {target}')
    tree = invoke('cargo', 'tree', '--locked', '-p', HOST, '--no-default-features',
                  '--edges', 'normal,build', '--prefix', 'none', '--format', '{p}')
    pure_leaks = sorted(set(line.split()[0] for line in tree.splitlines() if line)
                        & {name for name, layer in LAYERS.items() if layer == 'L1'})
    violations.extend(f'pure Host links {name}' for name in pure_leaks)
    scopes = Counter(f'{edge["from"]}->{edge["to"]}' for edge in edges if edge['kind'] != 'dev')
    return {'crates': LAYERS, 'edges': edges, 'production_matrix': dict(scopes),
            'pure_host_l1_crates': pure_leaks, 'violations': violations}


def module_inventory(capabilities):
    scopes = ('crates', 'web/src', 'kernel', 'sdk/domain', 'plugins/software-development')
    names = git('ls-files', '-z', '--', *scopes).decode().split('\0')
    production = {name for name in names
                  if Path(name).suffix in {'.rs', '.ts', '.tsx', '.mjs', '.js', '.json', '.css'}
                  and Path(name).is_file()
                  and not set(Path(name).parts) & {'tests', 'fixtures'}
                  and (not name.startswith('crates/') or '/src/' in name)}
    advertised = (set(capabilities['rpc']) | set(capabilities['platform_handlers'])
                  | {f'{item["id"]}/{item["version"]}' for item in capabilities['extensions']})
    contracts, assigned, violations = {}, {}, []
    for name, module in PLAN['modules'].items():
        entry = module['entry']
        checks = module['checks']
        if not (module['authority'] and entry and module['paths'] and checks):
            violations.append(f'incomplete module contract {name}')
        for path in module['paths']:
            if not Path(path).exists():
                violations.append(f'unknown path {path} for {name}')
        unknown = set(checks) - PLAN['steps'].keys()
        if unknown:
            violations.append(f'unknown acceptance checks {sorted(unknown)} for {name}')
        files = sorted(path for path in production if name in lookup(path))
        if not files:
            violations.append(f'no inventoried production files for {name}')
        for path in files:
            if path in assigned:
                violations.append(f'module ownership overlap: {path} {name}/{assigned[path]}')
            assigned[path] = name
        contracts[name] = {'files': len(files), 'checks': checks,
                           'advertised_entries': sorted(advertised & set(entry))}
    examples = {
        'workflow.execution.reconcile': ['L0-WORKFLOW'],
        'tests.project': ['L1-TEST'],
        'plugins/software-development/web/src/workflow/manager/WorkflowController.tsx': ['L2-SOFTWARE-UI'],
    }
    for key, expected in examples.items():
        if list(lookup(key)) != expected:
            violations.append(f'lookup mismatch for {key}')
    return {'registered': len(contracts), 'owned_file_count': len(assigned),
            'tracked_input_file_count': len(production),
            'contracts': contracts, 'lookup_examples': examples, 'violations': violations}


def main(output):
    advertised = json.loads(invoke('target/release/devdesk-host', 'capabilities', '--print'))
    catalog_file = output / 'platform-capabilities.json'
    write_json(catalog_file, advertised)
    existing_guard = subprocess.run(['bash', 'scripts/check/check-architecture.sh'], cwd=ROOT).returncode
    report = {'cargo': cargo_dependencies(), 'modules': module_inventory(advertised),
              **json.loads(invoke('node', 'scripts/quality/web-dependencies.mjs', str(catalog_file)))}
    report['advertised'] = {key: len(advertised[key]) for key in ('extensions', 'platform_handlers', 'rpc')}
    report['existing_rust_guard_exit_code'] = existing_guard
    for name in ('web', 'catalog'):
        report[name]['matrix'] = dict(Counter(f'{edge["from"]}->{edge["to"]}' for edge in report[name]['edges']))
    write_json(output / 'dependencies.json', report)
    failures = [violation for section in ('cargo', 'modules', 'web', 'catalog')
                for violation in report[section]['violations']]
    for scope, entry in report['requirements'].items():
        if scope != 'fixture/ecommerce':
            failures.extend(entry['violations'])
    guard = report['repository_web_guard']
    failures.extend(guard['engineering_vocabulary'])
    failures.extend(entry for values in guard['imports'].values() for entry in values)
    print(json.dumps({'violations': failures, 'cargo': report['cargo']['production_matrix'],
                      'web': report['web']['matrix'], 'catalog': report['catalog']['matrix'],
                      'modules': report['modules']['registered']}, ensure_ascii=False, indent=2))
    return int(bool(failures or existing_guard))


if __name__ == '__main__':
    raise SystemExit(main(Path(sys.argv[1]).resolve()))
