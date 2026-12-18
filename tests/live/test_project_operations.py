import unittest
from project_operations import changes, collect, summarize


class Client:
    project = 'p'
    priced = True

    def rpc(self, method, params):
        second = 'cursor' in params
        rate = {'revision': 'r', 'rule': 'micros_per_million_half_up_v1', 'currency': 'USD',
                'tiers': [{'through_input_tokens': 2, 'input': 0},
                          {'input': 1_000_000, 'output': 500_000, 'cached_input': 250_000,
                           'cache_write_input': 2_000_000}]}
        call = {'event_id': str(second), 'valid': True, 'cost_micros': 6 if self.priced else None,
                'usage': {'last': {'inputTokens': 5, 'outputTokens': 3, 'cachedInputTokens': 2,
                                   'cacheWriteInputTokens': 1, 'reasoningOutputTokens': 1,
                                   'totalTokens': 8}}}
        turn = {'turn_id': str(second), 'calls': [call], 'root_instance_id': 'r',
                'unknown_reason': None if self.priced else 'price_unavailable',
                'pricing': rate if self.priced else None}
        usage = {'complete': self.priced, 'next_cursor': None if second else 'next', 'turns': [turn],
                 'scope_totals': {'turn_count': 2, 'observed_calls': 2,
                                  'known_micros_by_currency': {'USD': 12} if self.priced else {},
                                  'unknown_cost_turns': 0 if self.priced else 2}}
        return {'project_id': 'p', 'snapshot': 42, 'tasks': [
            {'root_instance_id': 'r', 'completion_id': 'done', 'delivery_ms': 50,
             'status': 'completed', 'mode': 'agent_auto', 'usage': usage}]}


class ProjectOperations(unittest.TestCase):
    def test_two_attempts_one_root(self):
        c = Client()
        task = collect(c, 'r')
        self.assertEqual(summarize([task])['estimated_micros_per_acceptance'], {'USD': 12})
        with self.assertRaises(ValueError):
            summarize([task, task])
        c.priced = False
        unknown = summarize([collect(c, 'r')])
        self.assertIsNone(unknown['estimated_micros_per_acceptance'])
        self.assertEqual(unknown['workflow_accepted'], 1)

    def test_alert_transitions(self):
        item = {**collect(Client(), 'r'), 'alerts': ['lease_expired'], 'last_progress_at': 1}
        first = changes({}, [item])
        again = changes(first['active'], [item])
        self.assertEqual(again['transitions'], [])
        self.assertEqual(changes(again['active'], [{**item, 'alerts': []}])['transitions'][0]['state'], 'resolved')
