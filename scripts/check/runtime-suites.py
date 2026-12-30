#!/usr/bin/env python3
"""Run the service runtime suites by group, or by name, and report each result.

  python3 scripts/check/runtime-suites.py commit            what CI runs for every change
  python3 scripts/check/runtime-suites.py nightly           failover, capacity and storage
  python3 scripts/check/runtime-suites.py parity saga --jobs 2   named suites
  python3 scripts/check/runtime-suites.py --list

Needs Docker, MinIO, Node, curl with SigV4 and a built devdesk-host. `store` builds its own
test binary. Every suite owns its database, object store, ports and directories.
"""
import argparse
from concurrent.futures import ThreadPoolExecutor
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time
import uuid

ROOT = Path(__file__).resolve().parents[2]
ENTRY = ROOT / 'tests/entrypoints'
sys.path.insert(0, str(ROOT / 'scripts/domain'))
from docker_resources import DATABASE, lease

# `domain_runtime.py --suite NAME`. The value is the group.
LETTERS = {
    **dict.fromkeys('ABCEJNRST', 'commit'),
    **dict.fromkeys(['F', 'H', 'HA', 'K', 'L', 'WAL'], 'nightly'),
}
# Scripts with their own command line: (group, arguments, needs psycopg).
SCRIPTS = {
    'saga': ('commit', ['runtime_saga.py', '--quick'], False),
    'saga-settlement': ('commit', ['runtime_saga_settlement.py'], False),
    'saga-targets': ('commit', ['runtime_saga_targets.py'], False),
    'saga-manual': ('commit', ['runtime_saga_manual.py'], False),
    'saga-contract': ('commit', ['runtime_saga_contract.py'], False),
    'saga-payment': ('commit', ['runtime_saga_payment.py'], False),
    'saga-isolation': ('commit', ['runtime_saga_isolation.py'], False),
    'saga-orders': ('commit', ['runtime_saga_orders.py'], False),
    'saga-resend': ('commit', ['runtime_saga_resend.py'], False),
    # Its other cases drive the page, see MANUAL.
    'desk': ('commit', ['runtime_desk.py', 'lists', 'asked_again', 'split'], False),
    # `card` drives the page, see MANUAL.
    'tools': ('commit', ['runtime_tools.py', 'serves', 'contention', 'parameters', 'moved', 'revoked', 'rejected',
                         'repeats', 'undone', 'beside', 'together', 'split', 'definitions', 'harness'], False),
    'turns': ('commit', ['runtime_turns.py'], False),
    # `order` calls a real model, see MANUAL.
    'executor': ('commit', ['runtime_executor.py'], False),
    # `planted` needs its own build, see MANUAL.
    'parity': ('commit', ['runtime_parity.py', 'same', 'tool', 'order', 'reliability', 'ocr'], False),
    'replay': ('commit', ['runtime_replay.py'], False),
    'execution': ('commit', ['runtime_execution.py'], False),
    'failures': ('commit', ['runtime_failures.py'], False),
    # `upgraded` needs an older Host, see MANUAL.
    'states': ('commit', ['runtime_states.py', 'cancel', 'stops'], False),
    # `builtin` builds pages and `upgraded` needs an older Host, see MANUAL.
    'children': ('commit', ['runtime_children.py', 'both', 'moved', 'within', 'offered'], False),
    'configuration': ('commit', ['runtime_configuration.py'], False),
    'invariants': ('commit', ['runtime_invariants_planted.py'], False),
    'continuity': ('commit', ['runtime_continuity.py'], False),
    'backlog': ('commit', ['runtime_backlog.py'], False),
    'semantics': ('commit', ['runtime_semantics.py'], False),
    'migration': ('commit', ['runtime_migration.py'], False),
    'parallel': ('commit', ['runtime_parallel.py'], False),
    'idle': ('commit', ['runtime_idle.py'], False),
    'registry': ('commit', ['runtime_registry.py'], False),
    'members': ('commit', ['runtime_members.py'], False),
    'clients': ('commit', ['runtime_clients.py'], False),
    'review-model': ('commit', ['runtime_review_model.py'], False),
    'objects': ('commit', ['runtime_objects.py'], False),
    'policy': ('commit', ['runtime_policy.py'], False),
    'operators': ('commit', ['runtime_operators.py'], False),
    'tenants': ('commit', ['runtime_tenants.py'], False),
    'retention': ('commit', ['runtime_retention.py', 'basic', 'delegated', 'agents', 'written'],
                  False),
    'retention-ledger': ('commit', ['runtime_retention_ledger.py'], False),
    'retention-full': ('nightly', ['runtime_retention.py'], False),
    'saga-full': ('nightly', ['runtime_saga.py'], False),
    'saga-kit': ('commit', ['runtime_saga_kit.py'], False),
    'saga-tls': ('nightly', ['runtime_saga_tls.py'], False),
    'saga-rivals': ('nightly', ['runtime_saga_rivals.py'], False),
    'saga-promotion-v1': ('nightly', ['runtime_saga_promotion.py', '--layout', '1'], False),
    'saga-promotion-v2': ('nightly', ['runtime_saga_promotion.py', '--layout', '2'], False),
    'races': ('nightly', ['runtime_races.py'], False),
    'kills': ('nightly', ['runtime_kills.py'], False),
    'saga-races': ('nightly', ['runtime_saga_races.py'], False),
    'history': ('nightly', ['runtime_history.py'], False),
    'directory': ('nightly', ['runtime_directory.py'], False),
    'occupations': ('nightly', ['runtime_occupations.py'], False),
    'takeover': ('nightly', ['runtime_takeover.py'], False),
    'failover': ('nightly', ['runtime_failover.py'], False),
    'storage-checks': ('nightly', ['runtime_storage_checks.py'], True),
}
# These need something a hosted runner does not have. Run them by hand for a release.
MANUAL = {
    'D': 'inspection package and a local GLM-OCR model',
    'Q': 'inspection package and a local GLM-OCR model',
    'V': 'inspection package',
    'G': 'a signed-in Pi or DEVDESK_AGENT_OCI',
    'I': 'the same, and an older Host in DEVDESK_BASE_HOST',
    'U': 'DEVDESK_BASE_HOST (previous release), optional DEVDESK_LEGACY_HOST for the pre-launch offline migration',
    'W': 'Chromium and a built Web Core',
    'runtime_desk.py': 'Chromium and a built Web Core, for the cases pagination, approver, operator, decisions and dropped',
    'runtime_tools.py': 'Chromium and a built Web Core, for the case card',
    'runtime_executor.py': 'a model account in DEVDESK_AGENT_MODEL, for the case order',
    'runtime_executor_nodes.py': 'cgroup v2 in Docker, and in DEVDESK_NODE_HOST the Host built for its Linux',
    'runtime_children.py': 'an older Host in DEVDESK_BASE_HOST for the case upgraded, and `npm ci` in web for builtin',
    'runtime_deployment.py': 'root on a Linux that may be thrown away; the deployment job of runtime.yml runs it',
    'runtime_candidate.py': 'authorized inspection source and its reference archive',
    'runtime_inspection.py': 'inspection package and a local GLM-OCR model',
    'runtime_inspection_providers.py': 'a local GLM-OCR model',
    'runtime_onboarded.py': 'an onboarded package archive, the inputs of one of its orders, and the models it uses',
    'runtime_package.py': 'release archives from scripts/release/package.sh host sdk',
    'runtime_parity.py': 'a debug Host built with --features planted-rules, for the case planted',
    'runtime_states.py': 'an older Host in DEVDESK_BASE_HOST, for the case upgraded',
    'runtime_storage.py': 'an idle machine: it measures latency',
    'runtime_throughput.py': 'an idle machine: it measures throughput',
    'runtime_storage_probe.py': 'two Host builds to compare',
    'runtime_trust_contract.py': 'a built Web Core',
}
# Started by another suite with a deployment that already runs.
HELPERS = {'runtime_transactions.py': 'A', 'runtime_transactions_http.py': 'C'}
GROUPS = ('commit', 'nightly')


def names(group):
    found = [name for name, owner in LETTERS.items() if owner == group]
    found += [name for name, (owner, *_) in SCRIPTS.items() if owner == group]
    return ['store', *found] if group == 'commit' else found


def command(name, host, out):
    if name in LETTERS:
        return [sys.executable, '-B', ENTRY / 'domain_runtime.py', '--topology', 'machines',
                '--suite', name, '--host', host, '--out', out]
    _, script, database = SCRIPTS[name]
    python = os.environ.get('DEVDESK_STORAGE_PYTHON', sys.executable) if database else sys.executable
    return [python, '-B', ENTRY / script[0], *script[1:], '--host', host, '--out', out]


def store(log, env):
    """The store's own tests against one throwaway database."""
    name = 'devdesk-store-' + uuid.uuid4().hex[:12]
    docker = lambda *a: subprocess.run(['docker', *a], text=True, capture_output=True)
    with lease('store', DATABASE) as flags:
        started = docker('run', '-d', '--rm', *flags, '--name', name, '-e', 'POSTGRES_PASSWORD=store',
                         '-p', '127.0.0.1::5432', 'postgres:17-alpine')
        if started.returncode:
            log.write(started.stderr)
            return 1
        for _ in range(100):
            if docker('exec', name, 'pg_isready', '-h', '127.0.0.1', '-U', 'postgres').returncode == 0:
                break
            time.sleep(0.2)
        port = docker('port', name, '5432/tcp').stdout.split(':')[-1].strip()
        return subprocess.run(
            ['cargo', 'test', '--locked', '-p', 'devdesk-adapters', '--test', 'service_cluster',
             '--', '--ignored'], cwd=ROOT, stdout=log, stderr=subprocess.STDOUT,
            env={**env, 'DEVDESK_TEST_POSTGRES': f'postgresql://postgres:store@127.0.0.1:{port}/postgres'},
        ).returncode


def run(name, host, out, env):
    out = out / name
    out.mkdir(parents=True, exist_ok=True)
    start = time.monotonic()
    with (out / 'suite.log').open('w') as log:
        code = store(log, env) if name == 'store' else subprocess.run(
            command(name, host, out), cwd=ROOT, stdout=log, stderr=subprocess.STDOUT, env=env).returncode
    seconds = time.monotonic() - start
    print(f'{"PASS" if code == 0 else "FAIL"} {name} {seconds:.0f}s', flush=True)
    if code:
        lines = (out / 'suite.log').read_text(errors='replace').splitlines()
        print('\n'.join('    ' + line for line in lines[-25:]), flush=True)
    return name, code


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('suites', nargs='*', help='group or suite names')
    parser.add_argument('--host', type=Path, default=ROOT / 'target/debug/devdesk-host')
    parser.add_argument('--out', type=Path)
    parser.add_argument('--jobs', type=int, default=1, help='suites that may run at the same time')
    parser.add_argument('--list', action='store_true')
    args = parser.parse_args()
    if args.list or not args.suites:
        for group in GROUPS:
            print(f'{group}: {" ".join(names(group))}')
        for name, need in MANUAL.items():
            print(f'manual: {name} ({need})')
        return 0
    selected = [n for item in args.suites for n in (names(item) if item in GROUPS else [item])]
    unknown = [n for n in selected if n != 'store' and n not in LETTERS and n not in SCRIPTS]
    if unknown:
        parser.error(f'unknown or manual suites: {unknown}')
    out = (args.out or Path(tempfile.mkdtemp(prefix='devdesk-runtime-'))).resolve()
    env = {**os.environ, 'DEVDESK_SDK': str(ROOT / 'sdk/domain')}
    with ThreadPoolExecutor(args.jobs) as pool:
        results = list(pool.map(lambda n: run(n, args.host.resolve(), out, env), dict.fromkeys(selected)))
    failed = [name for name, code in results if code]
    print(f'{len(results) - len(failed)}/{len(results)} suites passed, evidence in {out}')
    return 1 if failed else 0


if __name__ == '__main__':
    raise SystemExit(main())
