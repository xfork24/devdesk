"""Synthetic rehearsals for the checker only. Never counted as study participants."""
import unittest
from first_use import TASKS, check_roster, first_result, score


class FirstUse(unittest.TestCase):
    def setUp(self):
        self.plan = {'participants': [], 'rehearsal': ['test'], 'developers': [], 'observers': ['a', 'b']}
        self.rows = []
        for n in range(10):
            identity = f'synthetic-{n}'
            cases = {}
            keys = list(TASKS)
            order = keys[n % 5:] + keys[:n % 5]
            self.plan['participants'].append({'id': identity, 'group': n // 5, 'trained': False,
                                            'consented': True, 'order': order, 'cases': cases})
            for index, key in enumerate(order):
                cases[key] = {'object': identity + key, 'role': 'reviewer', 'time_limit_ms': 50,
                              'start': 'open', 'finish': 'read'}
                self.rows.append({'participant': identity, 'task': key, 'attempt': 1, **cases[key],
                                  'started_ms': index * 100, 'ended_ms': index * 100 + 10,
                                  'signals': {**dict.fromkeys(TASKS[key][1], 'test-only'), 'mode': 'agent_auto'},
                                  'critical': False, 'helped': False, 'notes': 'test', 'readback': 'fixture',
                                  'ease': 7, 'judgements': {'a': True, 'b': True}})
        self.digest = check_roster(self.plan)['roster_digest']

    def test_first_attempt(self):
        def check(**patch):
            return first_result(self.plan['participants'][0]['cases']['U1'], 'U1',
                                {**self.rows[0], **patch}, ['a', 'b'])['passed']
        self.assertTrue(check())
        self.assertFalse(check(helped=True))
        self.assertFalse(check(ended_ms=51))
        self.assertFalse(check(object='wrong'))

    def test_rehearsal_excluded(self):
        self.plan['rehearsal'].append('synthetic-1')
        with self.assertRaises(ValueError):
            check_roster(self.plan)

    def test_grouped_medians_and_failure_review(self):
        self.rows[0]['helped'] = True
        self.assertFalse(score(self.plan, self.rows, self.digest)['passed'])
        self.rows[0]['failure_category'] = 'information'
        report = score(self.plan, self.rows, self.digest)
        self.assertTrue(report['passed'])
        self.assertEqual(report['breakdown']['task']['U1']['successes'], 9)
        self.assertEqual(report['breakdown']['group'][0]['helped'], 1)
        self.assertEqual(report['breakdown']['participant']['synthetic-0']['median_ms'], 10)
        self.plan['participants'][0]['order'] = self.plan['participants'][1]['order']
        with self.assertRaisesRegex(ValueError, 'rotate'):
            check_roster(self.plan)

    def test_frozen_and_stratified(self):
        self.assertTrue(score(self.plan, self.rows, self.digest)['passed'])
        self.rows[0]['critical'] = True
        self.assertFalse(score(self.plan, self.rows, self.digest)['passed'])
        self.rows[0]['critical'] = False
        self.rows[0]['helped'] = self.rows[9]['helped'] = True
        self.assertFalse(score(self.plan, self.rows, self.digest)['passed'])
        self.plan['participants'][0]['cases']['U1']['time_limit_ms'] += 1
        with self.assertRaises(ValueError):
            score(self.plan, self.rows, self.digest)
