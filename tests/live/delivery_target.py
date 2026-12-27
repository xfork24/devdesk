"""Fail closed before booting a test Host, including on a resumed delivery."""
import hashlib
import json
import os
import re
import signal
import subprocess
import tempfile
from collections import Counter


def require(condition, message):
    if not condition:
        raise ValueError(message)


def _codex_account(home, data):
    # Match CodexAuthentication::credential_reference across token refreshes.
    try:
        tokens = json.loads(data)['tokens']
        account = tokens['account_id']
        owner = tokens.get('login_owner_id')
        require(isinstance(account, str) and account, 'Missing Codex account')
        key = [str(home), account, owner if isinstance(owner, str) else account]
        return hashlib.sha256(json.dumps(key, ensure_ascii=False, separators=(',', ':')).encode()).hexdigest()
    except (ValueError, TypeError, KeyError):
        raise ValueError('Invalid Codex account credentials') from None


def install_probe_auth(dataset, source, *, resume=False):
    """Install one private copy. Return its cleanup to call after the Host exits."""
    home = dataset / 'core/credentials/codex'
    require(home.resolve() == home and home.is_dir(), 'Expected a private Codex home')
    with source.open('rb') as credentials:
        original = os.fstat(credentials.fileno())
        data = credentials.read()
    account = _codex_account(home, data)
    directory = home.parent / 'codex-accounts' / account
    primary = home / 'auth.json'
    paths = (directory / 'auth.pending', directory / 'auth.json', primary)
    require(all(p.resolve() == p and not p.exists() for p in paths),
            'Refusing to replace existing probe credentials')

    def cleanup():
        conflict = False
        for path in paths:
            try:
                require(path.resolve() == path, 'Redirected credential path')
                if not path.exists():
                    continue
                current = path.stat()
                require(path.is_file() and current.st_nlink == 1 and not os.path.samestat(current, original),
                        'Unexpected credential file')
                body = path.read_bytes()
                # An interrupted Host can leave a prefix of the current primary copy.
                partial = False
                if path.name == 'auth.pending' and primary.resolve() == primary and primary.is_file():
                    active = primary.read_bytes()
                    partial = active.startswith(body) and _codex_account(home, active) == account
                require(partial or _codex_account(home, body) == account, 'Credential owner changed')
                path.unlink()
            except (OSError, ValueError, RuntimeError):
                conflict = True
        require(not conflict, 'Could not safely clean private Codex credentials')

    # Publish only complete bytes, exclusively, with the temporary file's 0600 mode.
    def publish(path):
        with tempfile.NamedTemporaryFile(dir=path.parent) as pending:
            pending.write(data)
            pending.flush()
            os.link(pending.name, path)

    publish(primary)
    # A frozen session can launch before any new binding archives the account.
    # Only restore this exact identity in its existing private account directory.
    if resume and directory.is_dir():
        try:
            require(directory.resolve() == directory and not directory.stat().st_mode & 0o077,
                    'Expected a private frozen account directory')
            publish(directory / 'auth.json')
        except BaseException:
            primary.unlink()
            raise
    return cleanup


def stop_probe_host(child, cleanup):
    """Drain only our child before removing credentials that it can recreate."""
    if child is None:
        return
    try:
        if child.poll() is None:
            child.send_signal(signal.SIGINT)
            try:
                child.wait(timeout=60)
            except subprocess.TimeoutExpired:
                child.terminate()
                try:
                    child.wait(timeout=15)
                except subprocess.TimeoutExpired:
                    child.kill()
                    child.wait()
    finally:
        if cleanup is not None:
            cleanup()


def is_self_target(repository, branch, revision):
    return bool(repository == 'xfork24/devdesk' and
            re.fullmatch(r'codex/teams-live-g1-[a-z0-9][a-z0-9-]{0,75}', branch or '') and
            re.fullmatch('[0-9a-f]{40}', revision or ''))


def is_isolated_target(repository, branch, revision):
    return is_self_target(repository, branch, revision) or bool(
        repository == 'xfork24/devdesk-project-2' and
        re.fullmatch(r'codex/agent-teams-acceptance-[a-z0-9][a-z0-9-]{0,75}', branch or '') and
        re.fullmatch('[0-9a-f]{40}', revision or ''))


def delivery_target(repository, branch, revision):
    result = {'repository': repository, 'mainline': branch}
    if repository in ('xfork24/devdesk', 'xfork24/devdesk-project-2'):
        require(is_isolated_target(repository, branch, revision),
                'Delivery needs an approved isolated branch and exact initial commit')
        result['branch_namespace'] = branch
    else:
        require(repository == 'xfork24/devdesk-integration-test', 'Unknown test repository')
    return result


def verify_target(connection, revision, directory, resume):
    if resume:
        saved = json.loads((directory / 'context.json').read_text())
        require((saved['github_repo'], saved['mainline'], saved.get('initial_sha'), saved.get('branch_namespace'))
                == (connection['repository'], connection['mainline'], revision, connection.get('branch_namespace')),
                'Resume must retain the same repository, branch, namespace and initial commit')
    branch = connection.get('branch_namespace')
    if branch:
        policy = directory / 'data/core/github-publication-policy.json'
        require(not policy.is_symlink(), 'Publication policy must be local')
        targets = json.loads(policy.read_text())['targets']
        # The Host accepts wildcard feature branches only in local_unprotected mode.
        for target in targets:
            mode = target.get('policy')
            require(isinstance(mode, dict) and mode.get('mode') in ('local_unprotected', 'protected'),
                    'Every publication target needs an explicit Host policy mode')
            if target.get('branch') == branch + '-features/*':
                require(mode == {'mode': 'local_unprotected'},
                        'Feature branch wildcards require a local_unprotected policy')
        require(len(targets) == 2 and len({t['actor_id'] for t in targets}) == 1 and
                all(t['repository'] == connection['repository'] and type(t['actor_id']) is int and
                    t['actor_id'] > 0 for t in targets) and
                {t['branch'] for t in targets} == {branch, branch + '-features/*'},
                'Policy must permit only the isolated target and its own feature branches')


def usage_snapshot(client, root):
    """Verify project-scoped pages and retain raw provider and missing-cost evidence."""
    for attempt in range(3):
        pages, turns, totals, currency = [], set(), Counter(), Counter()
        params = {'view': 'usage', 'root_instance_id': root, 'limit': 50}
        while True:
            try:
                page = client.rpc('query.sessions', params.copy())
            except RuntimeError as error:
                if ': usage_snapshot_changed:' not in str(error) or attempt == 2:
                    raise
                break
            pages.append(page)
            scope = page['scope_totals']
            require(page['project_id'] == client.project and scope == pages[0]['scope_totals'],
                    'Usage scope or total changed')
            require(page['complete'] == (scope['turn_count'] > 0 and scope['unknown_cost_turns'] == 0)
                    and page['cost_micros_by_currency'] ==
                    (scope['known_micros_by_currency'] if page['complete'] else None),
                    'Missing cost must stay unknown')
            for turn in page['turns']:
                require(turn['turn_id'] not in turns, 'Duplicate usage turn')
                turns.add(turn['turn_id'])
            subtotal = dict(page['page_totals'])
            require(len(page['turns']) == subtotal['turn_count'], 'Usage page count mismatch')
            currency.update(subtotal.pop('known_micros_by_currency'))
            totals.update(subtotal)
            if page['next_cursor'] is None:
                require(dict(totals, known_micros_by_currency=dict(currency)) == scope, 'Usage totals mismatch')
                return pages
            require(page['turns'], 'Empty nonterminal usage page')
            params['cursor'] = page['next_cursor']
