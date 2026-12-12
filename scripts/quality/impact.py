"""Resolve owners and regressions against the same contracts used by the Host."""

from collections import defaultdict
import json
from pathlib import Path
import subprocess


ROOT = Path(__file__).resolve().parents[2]
PLAN = json.loads(Path(__file__).with_name('pilots.json').read_text())
MODULES = PLAN['modules']
STEPS = PLAN['steps']


def git(*args):
    return subprocess.check_output(['git', *args], cwd=ROOT)


def matches(key, path):
    return key == path.rstrip('/') or key.startswith(path.rstrip('/') + '/')


def owner(key):
    if key in MODULES:
        return key
    if key in ENTRIES:
        return ENTRIES[key]
    if '..' in Path(key).parts:
        return None
    paths = [(len(path.rstrip('/')), name) for name, item in MODULES.items()
             for path in item['paths'] if matches(key.rstrip('/'), path)]
    if not paths:
        return None
    best = max(paths)[0]
    names = {name for size, name in paths if size == best}
    if len(names) != 1:
        raise ValueError(f'ambiguous ownership: {key} {sorted(names)}')
    return names.pop()


def registry():
    entries = {}
    for name, module in MODULES.items():
        for key in module['entry']:
            if key in entries:
                raise ValueError(f'duplicate authority for {key}')
            entries[key] = name
    rpc = {}
    for crate in ('spi', 'engineering'):
        path = f'crates/{crate}/src/rpc_contracts.json'
        inventory = json.loads((ROOT / path).read_text())
        for route in inventory.get('http', []):
            entries[route['path']] = entries[f"{route['method']} {route['path']}"] = 'L0-HOST'
        for item in inventory['entries']:
            method = item['method']
            if method in rpc:
                raise ValueError(f'duplicate public method: {method}')
            rpc[method] = {'source': path, 'access': item['access'], 'scope': item['scope'],
                           'precondition': item['precondition'], 'assembly': 'L0-HOST'}
            # Match families only for actual inventory members. A typo cannot select a small suite.
            if method not in entries:
                candidates = [(len(prefix), name) for name, module in MODULES.items()
                              for prefix in module.get('families', [])
                              if method == prefix or method.startswith((prefix + '.', prefix + '_'))]
                if not candidates or len([c for c in candidates if c[0] == max(candidates)[0]]) != 1:
                    raise ValueError(f'no unique authority for {method}')
                entries[method] = max(candidates)[1]
            if entries[method].startswith('L1-') != (crate == 'engineering'):
                raise ValueError(f'wrong layer for {method}')
    software = json.loads((ROOT / 'plugins/software-development/domain.json').read_text())
    for method in software['runtime']['handlers']:
        entries[method] = 'L2-SOFTWARE-POLICY'
    for target in software['ui']['targets']:
        for binding in target['bindings']:
            entries[binding['contribution']] = 'L2-SOFTWARE-UI'
    return entries, rpc


ENTRIES, RPC = registry()


def lookup(key):
    name = owner(key)
    if not name:
        return {}
    item = {**MODULES[name], 'entry': sorted(k for k, value in ENTRIES.items() if value == name),
            'scenarios': [k for k, rule in PLAN['scenarios'].items() if name in rule['modules']]}
    if key in RPC:
        item['contract'] = RPC[key]
    if key in PLAN['generated']:
        item['generated_from'] = PLAN['generated'][key]
    return {name: item}


def closure(checks):
    selected = set(checks)
    todo = list(selected)
    while todo:
        for need in STEPS[todo.pop()].get('needs', []):
            if need not in selected:
                selected.add(need)
                todo.append(need)
    return [name for name in STEPS if name in selected]


def selection(changes):
    reasons = defaultdict(set)
    scenarios = set()
    direct = {}
    broad = []
    for path in sorted(set(changes)):
        name = owner(path)
        direct[path] = name
        if not name or (path not in ENTRIES and path not in MODULES and not (ROOT / path).exists()):
            broad.append(f'unknown: {path}')
        elif name in PLAN['shared'] or any(matches(path, p) for p in PLAN['contracts']):
            broad.append(f'shared {name}: {path}')
        else:
            for check in MODULES[name]['checks']:
                reasons[check].add(name)
            scenarios.update(k for k, rule in PLAN['scenarios'].items() if name in rule['modules'])
    if not direct:
        broad.append('no changed paths')
    if broad:
        scenarios.update(PLAN['scenarios'])
        for check in STEPS:
            reasons[check].add('full suite')
    for scenario in scenarios:
        for check in PLAN['scenarios'][scenario]['checks']:
            reasons[check].add(scenario)
    checks = closure(reasons)
    for check in checks:
        for need in STEPS[check].get('needs', []):
            reasons[need].add(f'required by {check}')
    return {'owners': direct, 'full_suite_reasons': broad, 'scenarios': sorted(scenarios),
            'checks': {check: sorted(reasons[check]) for check in checks}}


def module_inventory(capabilities=None):
    scopes = ('crates', 'web/src', 'kernel', 'sdk/domain', 'plugins/software-development')
    names = git('ls-files', '-z', '--', *scopes, 'permissions', 'schemas', 'sql', 'scripts/rust').decode().split('\0')
    production = {name for name in names
                  if Path(name).suffix in {'.rs', '.ts', '.tsx', '.mjs', '.js', '.json', '.css'}
                  and not set(Path(name).parts) & {'tests', 'fixtures'}
                  and (not name.startswith('crates/') or '/src/' in name)
                  and name.startswith(scopes)}
    original = len(production)
    production.update(path for path in names if path and (
        path.startswith(('permissions/', 'schemas/', 'sql/', 'scripts/rust/'))
        or path.endswith(('/build.rs', '/build.py', '.py', '.cjs', '.jsx'))))
    assigned = {name: owner(name) for name in sorted(production)}
    advertised = set(RPC)
    violations = []
    if capabilities is not None:
        if set(capabilities['rpc']) != advertised:
            violations.append('Host RPC differs from public inventory')
        for item in capabilities['extensions']:
            advertised.add(f'{item["id"]}/{item["version"]}')
            for kind in ('handlers', 'hooks', 'provided_inputs', 'core_inputs'):
                advertised.update(item[kind])
        advertised.update(capabilities['platform_handlers'])
        advertised.update(capabilities['core_inputs'])
    violations.extend(f'unowned production file: {key}' for key, name in assigned.items() if not name)
    violations.extend(f'unowned public entry: {key}' for key in sorted(advertised - ENTRIES.keys()))
    contracts = {}
    for name, module in MODULES.items():
        files = list(assigned.values()).count(name)
        if not (files and module['authority'] and module['entry'] and module['paths'] and
                module['checks'] and module['rollback'] and
                set(module['depends_on']) <= MODULES.keys() and set(module['checks']) <= STEPS.keys()):
            violations.append(f'incomplete module contract {name}')
        for path in module['paths']:
            if not (ROOT / path).exists():
                violations.append(f'unknown path {path} for {name}')
        contracts[name] = {**lookup(name)[name], 'files': files,
                           'advertised_entries': sorted(k for k in advertised if ENTRIES.get(k) == name)}
    for key, rule in PLAN['scenarios'].items():
        if not (rule['checks'] and set(rule['checks']) <= STEPS.keys() and
                rule['modules'] and set(rule['modules']) <= MODULES.keys()):
            violations.append(f'invalid scenario {key}')
    for i, (name, step) in enumerate(STEPS.items()):
        if not set(step.get('needs', [])) <= set(list(STEPS)[:i]):
            violations.append(f'missing or out-of-order prerequisite for {name}')
    for key, inputs in PLAN['generated'].items():
        if not owner(key) or any(not (ROOT / path).exists() for path in inputs):
            violations.append(f'unknown generator for {key}')
    return {'registered': len(contracts), 'owned_file_count': sum(bool(v) for v in assigned.values()),
            'tracked_input_file_count': len(production), 'pilot_scope_files': original,
            'registered_rpc': len(RPC), 'owned_rpc': len(RPC.keys() & ENTRIES.keys()),
            'contracts': contracts, 'files': assigned, 'generated': PLAN['generated'], 'violations': violations}
