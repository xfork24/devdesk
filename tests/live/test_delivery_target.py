"""The real delivery probe must enforce its target even under python -O."""
import hashlib
import json
import os
import runpy
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import Mock, patch
from delivery_target import delivery_target, install_probe_auth, stop_probe_host, usage_snapshot, verify_target
from engineering_evidence import check_scope


class PrivateCredentialsTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.dataset = Path(temp.name).resolve() / 'data'
        self.home = self.dataset / 'core/credentials/codex'
        self.home.mkdir(parents=True)
        self.primary = self.home / 'auth.json'
        self.source = self.dataset.parent / 'source.json'
        self.source.write_bytes(self.auth('initial'))

    @staticmethod
    def auth(value, owner='owner'):
        return json.dumps({'tokens': {'account_id': 'account', 'login_owner_id': owner,
                                     'access_token': value}}).encode()

    def copy_for(self, owner='owner'):
        identity = json.dumps([str(self.home), 'account', owner], separators=(',', ':')).encode()
        directory = self.home.parent / 'codex-accounts' / hashlib.sha256(identity).hexdigest()
        directory.mkdir(parents=True, exist_ok=True)
        return directory / 'auth.json'

    def test_refresh_shutdown_and_resume_only_clean_the_installed_account(self):
        other = self.copy_for('another')
        other.write_bytes(self.auth('untouched', 'another'))
        for resumed in (False, True):
            cleanup = install_probe_auth(self.dataset, self.source)
            self.assertEqual(self.primary.stat().st_mode & 0o777, 0o600)
            copy = self.copy_for()
            pending = copy.with_suffix('.pending')
            child = Mock()
            child.poll.return_value = None

            def stopped(timeout=None):
                if resumed and timeout:
                    raise subprocess.TimeoutExpired('fixture', timeout)
                self.primary.write_bytes(self.auth('refreshed'))
                copy.write_bytes(self.auth('independent refresh'))
                pending.write_bytes(self.primary.read_bytes()[:12])

            child.wait.side_effect = stopped
            stop_probe_host(child, cleanup)
            self.assertEqual(child.kill.called, resumed)
            self.assertFalse(any(p.exists() for p in (copy, self.primary, pending)))
            self.assertEqual(self.source.read_bytes(), self.auth('initial'))
            self.assertEqual(other.read_bytes(), self.auth('untouched', 'another'))

    def test_resume_restores_only_matching_frozen_account_before_session_start(self):
        copy = self.copy_for()
        copy.parent.chmod(0o700)
        other = self.copy_for('another')
        cleanup = install_probe_auth(self.dataset, self.source, resume=True)
        self.assertEqual(copy.read_bytes(), self.source.read_bytes())
        self.assertEqual(copy.stat().st_mode & 0o777, 0o600)
        self.assertFalse(copy.samefile(self.primary))
        self.assertFalse(other.exists())
        cleanup()
        self.assertFalse(copy.exists())
        self.assertFalse(self.primary.exists())
        copy.parent.chmod(0o755)
        with self.assertRaisesRegex(ValueError, "private frozen account"):
            install_probe_auth(self.dataset, self.source, resume=True)
        self.assertFalse(self.primary.exists())

    def test_existing_and_redirected_files_are_never_owned(self):
        copy = self.copy_for()
        for path in (copy, copy.with_suffix('.pending'), self.primary):
            path.write_bytes(self.auth('preexisting'))
            with self.assertRaises(ValueError):
                install_probe_auth(self.dataset, path)
            self.assertEqual(path.read_bytes(), self.auth('preexisting'))
            path.unlink()
        self.primary.symlink_to(self.source)
        with self.assertRaises(ValueError):
            install_probe_auth(self.dataset, self.source)
        self.primary.unlink()
        cleanup = install_probe_auth(self.dataset, self.source)
        copy.symlink_to(self.source)
        with self.assertRaisesRegex(ValueError, 'Could not safely clean'):
            cleanup()
        self.assertTrue(copy.is_symlink())
        self.assertFalse(self.primary.exists())
        self.assertEqual(self.source.read_bytes(), self.auth('initial'))

    def test_changed_owner_and_invalid_input_are_preserved_without_leaking(self):
        cleanup = install_probe_auth(self.dataset, self.source)
        self.primary.write_bytes(self.auth('private', 'changed'))
        with self.assertRaises(ValueError) as error:
            cleanup()
        self.assertNotIn('changed', str(error.exception))
        self.assertEqual(self.primary.read_bytes(), self.auth('private', 'changed'))
        self.primary.unlink()
        self.source.write_bytes(b'not-json-secret')
        with self.assertRaisesRegex(ValueError, '^Invalid Codex account credentials$'):
            install_probe_auth(self.dataset, self.source)
        self.assertFalse(self.primary.exists())

    def test_confined_role_cleans_owner_fallback_before_dataset_removal(self):
        import probe_confined_role as probe
        self.source.write_bytes(b'{"tokens":{"account_id":"account"}}')
        result = self.dataset.parent / 'result.json'
        argv = ['probe', '--binary', 'fixture', '--auth-file', str(self.source), '--output', str(result)]
        host = Mock()
        host.poll.return_value = None
        copied = []

        def start(args, stdout, **_kwargs):
            self.home = Path(args[2]) / 'core/credentials/codex'
            self.home.mkdir(parents=True)
            stdout.write('http://127.0.0.1:1\n')
            stdout.flush()
            return host

        def exercise(_client, _canary):
            copied.append(self.copy_for('account'))
            copied[0].write_bytes(self.source.read_bytes())
            return {'passed': True}

        def stop(child, cleanup):
            stop_probe_host(child, cleanup)
            self.assertTrue(self.home.exists())
            self.assertFalse(copied[0].exists())
            self.assertFalse((self.home / 'auth.json').exists())

        with (patch.dict(os.environ), patch('sys.argv', argv), patch('subprocess.Popen', side_effect=start),
              patch.object(probe, 'Client'), patch.object(probe, 'exercise', exercise),
              patch.object(probe, 'stop_probe_host', stop)):
            probe.main()
        self.assertEqual(json.loads(result.read_text()), {'passed': True})
        self.assertTrue(self.source.exists())

    def test_workflow_error_and_external_url(self):
        script = Path(__file__).with_name('probe_streamlined_workflow.py')
        fixture = self.dataset.parent / 'fixture'
        fixture.write_bytes(b'fixture')
        argv = [str(script), '--binary', str(fixture), '--domain-zip', str(fixture),
                '--report-directory', str(self.dataset.parent), '--requirement-file', str(fixture),
                '--github-repo', 'xfork24/devdesk-integration-test', '--codex-auth-source', str(self.source)]
        child = Mock()
        child.poll.return_value = 1

        def start(_args, stdout, **_kwargs):
            stdout.write('http://127.0.0.1:1\n')
            stdout.flush()
            return child

        def fail(_method):
            if external:
                self.assertEqual(self.primary.read_bytes(), b'preexisting')
            else:
                self.assertEqual(self.primary.read_bytes(), self.source.read_bytes())
                self.copy_for().write_bytes(self.auth('refreshed'))
            raise RuntimeError('offline failure')

        for external in (False, True):
            if external:
                self.primary.write_bytes(b'preexisting')
                argv.extend(['--url', 'http://127.0.0.1:1'])
            with patch('sys.argv', argv), patch('subprocess.Popen', side_effect=start) as launch, patch('client.Client') as client:
                client.return_value.rpc.side_effect = fail
                with self.assertRaisesRegex(RuntimeError, 'offline failure'):
                    runpy.run_path(str(script), run_name='__main__')
                self.assertEqual(launch.called, not external)
            self.assertFalse(self.copy_for().exists())
            self.assertEqual(self.primary.exists(), external)
            self.assertEqual(self.source.read_bytes(), self.auth('initial'))


class DeliveryTargetTests(unittest.TestCase):
    def test_authorized_project_repository_keeps_its_exact_branch_fence(self):
        repo = 'xfork24/devdesk-project-2'
        branch = 'codex/agent-teams-acceptance-20261213'
        sha = 'a' * 40
        connection = delivery_target(repo, branch, sha)
        self.assertEqual(connection['branch_namespace'], branch)
        context = dict(github_repo=repo, mainline=branch, initial_sha=sha, branch_namespace=branch)
        check_scope(context, repo)
        for invalid in ('main', branch + '/main', 'codex/teams-live-g1-abc', branch + '-features/a'):
            with self.assertRaises(ValueError):
                delivery_target(repo, invalid, sha)
        with self.assertRaises(ValueError):
            delivery_target(repo, branch, 'HEAD')
        for invalid in (dict(context, mainline='main'), dict(context, branch_namespace=None)):
            with self.assertRaises(AssertionError):
                check_scope(invalid, repo)

    def test_guard_on_first_run_and_resume(self):
        repo, branch, sha = 'xfork24/devdesk', 'codex/teams-live-g1-abc', 'a' * 40
        external = 'xfork24/devdesk-integration-test'
        check_scope(dict(github_repo=external, branch_namespace=None), external)
        for args in [(repo, 'main', sha), (repo, branch + '/main', sha), (repo, 'codex/teams-live-other', sha),
                     ('unrelated/test', branch, sha), (repo, branch, 'HEAD')]:
            with self.assertRaises(ValueError):
                delivery_target(*args)
        connection = delivery_target(repo, branch, sha)
        with tempfile.TemporaryDirectory() as d:
            directory = Path(d)
            path = directory / 'data/core/github-publication-policy.json'
            path.parent.mkdir(parents=True)
            targets = [dict(repository=repo, actor_id=42, branch=b) for b in (branch, branch + '-features/*')]
            path.write_text(json.dumps(dict(targets=targets)))
            with self.assertRaisesRegex(ValueError, 'explicit Host policy mode'):
                verify_target(connection, sha, directory, False)
            targets = [dict(t, policy={'mode': 'local_unprotected'}) for t in targets]
            path.write_text(json.dumps(dict(targets=[targets[0], dict(targets[1], policy={'mode': 'protected'})])))
            with self.assertRaisesRegex(ValueError, 'wildcards'):
                verify_target(connection, sha, directory, False)
            path.write_text(json.dumps(dict(targets=targets)))
            verify_target(connection, sha, directory, False)
            (directory / 'context.json').write_text(json.dumps(dict(github_repo=repo, mainline=branch,
                                                                    initial_sha=sha, branch_namespace=branch)))
            verify_target(connection, sha, directory, True)
            with self.assertRaises(ValueError):
                verify_target(connection, 'b' * 40, directory, True)
            path.write_text(json.dumps(dict(targets=targets + [dict(targets[0], branch='main')])))
            with self.assertRaises(ValueError):
                verify_target(connection, sha, directory, False)

    def test_usage_restarts_on_change_and_counts_missing_cost_once(self):
        client = Mock(project='p')
        part = dict(turn_count=1, unknown_cost_turns=1, known_micros_by_currency={})
        page = dict(project_id='p', turns=[dict(turn_id='1')], next_cursor={'after': '1'},
                    scope_totals=dict(part, turn_count=2, unknown_cost_turns=2),
                    page_totals=part, complete=False, cost_micros_by_currency=None)
        last = dict(page, turns=[dict(turn_id='2')], next_cursor=None)
        client.rpc.side_effect = [page, RuntimeError('query.sessions: usage_snapshot_changed: retry'), page, last]
        self.assertEqual(usage_snapshot(client, 'root'), [page, last])
        for final in [dict(last, turns=page['turns']), dict(last, cost_micros_by_currency={}),
                      dict(last, page_totals=dict(part, unknown_cost_turns=0))]:
            client.rpc.side_effect = [page, final]
            with self.assertRaises(ValueError):
                usage_snapshot(client, 'root')


if __name__ == '__main__':
    unittest.main()
