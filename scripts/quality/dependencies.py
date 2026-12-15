"""Measure production dependency direction and the pilot module inventory."""

from collections import Counter
import json
from pathlib import Path
import subprocess
import sys

from impact import ROOT, module_inventory
from run import write_json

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
        # The ecommerce package is a compatibility fixture outside the product pilot.
        if scope != 'L2/ecommerce':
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
