import unittest
from first_use import digest
from operations_cohort import MODES, RECOVERY, ESCALATION, TERMINALS, TRACE, register, outcome, launch, effects


def case(mode='agent_auto'):
    keys = dict(goal='schedule', expected='published', model='m', harness='h', permissions='readonly',
                currency='USD', max_micros=20, deadline_ms=900, inputs_digest=digest({'date': 10}),
                reviews=['signer'], forbidden=['mail'])
    return dict(group='delivery', id='1', mode=mode, domain='schedule', project='p', configuration='config',
                owner='work', epoch=2, revision=1, criteria=keys, command_id='cmd')


def fixture(mode='agent_auto'):
    c = case(mode)
    a = dict(root='r', raw='external/snapshot', configuration='config', permissions='readonly', command_id='cmd',
             inputs_digest=c['criteria']['inputs_digest'], unauthorized=[], effects=[], events=[], external_ids=[],
             reviews=['signer'], available_at=200, accepted_by='owner', result='published', rescues=[])
    task = dict(project_id='p', owner_id='work', root_instance_id='r', mode=mode, truncated=[], created_at=10,
                usage={'complete': True, 'scope_totals': {'known_micros_by_currency': {'USD': 12}}, 'turns': [
                    dict(harness='h', model='m', calls=[dict(valid=True, event_id='call')], session_id='s')]},
                controllers=[dict(session_id='s', policy_digest='policy')], admission_id='a',
                proposal_digest='d', completion_id='k', status='completed', wait_ms=7)
    return c, task, a


class OperationsCohort(unittest.TestCase):
    def test_frozen_sample(self):
        cases = []

        def add(domain, group, **params):
            key = str(len(cases))
            c = {**case(), **params, 'id': key, 'domain': domain, 'owner': key, 'command_id': key, 'group': group}
            cases.append(c)
            return c['criteria']
        for domain in ['a', 'b']:
            for mode, n in MODES.items():
                add(domain, 'control', mode=mode)
                for i in range(n):
                    criteria = add(domain, 'delivery', mode=mode, late_digest='next', collaboration=True)
                    criteria.update(goal=f'{mode}{i}', harness=f'h{i % 2}')
            for terminal in sorted(TERMINALS) + ['accepted'] * 9:
                add(domain, 'trace', terminal=terminal)
        for group, counts in [('recovery', RECOVERY), ('escalation', dict.fromkeys(ESCALATION, 1))]:
            for fault, n in counts.items():
                for _ in range(n):
                    add('a', group, fault=fault, inject_at='job', path='stop', recipient='lead', max_effects=1)
        self.assertEqual(register(cases)['counts']['delivery'], 20)
        cases[0]['criteria']['model'] = 'different'
        with self.assertRaisesRegex(ValueError, 'unmatched'):
            register(cases)

    def test_modes_and_unknown_price(self):
        for mode in MODES:
            c, task, a = fixture(mode)
            self.assertTrue(outcome(c, task, a)['passed'])
            task['usage']['complete'] = False
            self.assertFalse(outcome(c, task, a)['passed'])
            task['mode'] = 'wrong'
            with self.assertRaisesRegex(ValueError, 'wrong launch'):
                outcome(c, task, a)

    def test_unknown_receipt_no_resend(self):
        c, task, a = fixture()
        event = dict(at=100, effect='e', source='remote-log')
        a['events'] = [{**event, 'state': name} for name in ['sent', 'unknown']]
        self.assertFalse(outcome(c, task, a)['passed'])
        a['events'].append({**event, 'state': 'sent'})
        with self.assertRaisesRegex(ValueError, 'reissued'):
            effects(c, a)
        a['events'][-1]['state'] = 'applied'
        a['external_ids'] = ['ext']
        self.assertTrue(outcome(c, task, a)['passed'])

    def test_launch_preserves_saved_selection(self):
        class Client:
            project = 'p'
            mode = 'agent_auto'

            def rpc(self, method, params):
                if method == 'query.domain.entity':
                    return dict(id='work', revision=1, data={'date': 10})
                if method == 'query.work_configuration':
                    return dict(configuration=dict(id='config', data=dict(orchestration=dict(mode=self.mode))))
                return dict(execution_id='r')
        client = Client()
        self.assertEqual(launch(client, case(), 'pinned')['command']['work_configuration_ref'], 'config')
        client.mode = 'manual'
        with self.assertRaisesRegex(ValueError, 'selection'):
            launch(client, case(), 'pinned')

    def test_project_goal_keeps_package_and_project_frozen(self):
        class Client:
            project = 'p'

            def rpc(self, method, params):
                if method == 'query.workspace':
                    return dict(active_project=dict(id='p', revision=1))
                return dict(execution_id='r', digest='config')

        c = dict(case(), goal_only=True, owner='p')
        c['criteria']['inputs_digest'] = digest(c['criteria']['goal'])
        command = launch(Client(), c, 'fixed')['command']
        self.assertEqual(command['user_request'], 'schedule')
        self.assertNotIn('entity_id', command)
        self.assertNotIn('workflow_ref', command)
        c['mode'] = 'manual'
        with self.assertRaisesRegex(ValueError, 'goal-only'):
            launch(Client(), c, 'fixed')

    def test_reverse_lookup_mismatch(self):
        c, task, a = fixture()
        c.update(group='trace', terminal='accepted')
        source = dict.fromkeys(TRACE, 'value')
        source.update(project='p', owner='work', root='r', call='call', artifact_sha256='a' * 64)
        task.update(steps=[dict(id='value', input_digest='value')], actions=[dict(id='value')])
        a.update(from_result=source, from_source=source.copy(), frozen_configuration='value',
                 terminal='accepted', participants=['w'])
        self.assertTrue(outcome(c, task, a)['passed'])
        for key in ['artifact_sha256', 'revision', 'project', 'signer', 'execution']:
            a['from_source'] = {**source, key: 'other'}
            with self.assertRaisesRegex(ValueError, 'misbound'):
                outcome(c, task, a)
