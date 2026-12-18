"""Public producer/consumer compatibility for paired improvement outcomes."""
import json
from pathlib import Path
import unittest

import jsonschema


ROOT = Path(__file__).resolve().parents[2]
CATALOG = ROOT / 'plugins/software-development/catalog'


def published():
    manifest = json.loads((CATALOG / 'manifest.json').read_text())
    return [json.loads((CATALOG / path).read_text())
            for paths in manifest['types'].values() for path in paths]


class ImprovementFeedbackContractTests(unittest.TestCase):
    def setUp(self):
        self.sources = published()

    def latest_feedback_schema(self, identity):
        workflow = max((source for source in self.sources if source['identity'] == identity),
                       key=lambda source: source['revision'])
        delivery = workflow['data']['inputs']['feedback']['delivery_ref']
        source = next(source for source in self.sources
                      if f"{source['identity']}:{source['revision']}" == delivery)
        return jsonschema.Draft202012Validator(source['data']['content_schema'])

    def test_current_feedback_accepts_each_actual_terminal_outcome(self):
        for workflow in ['workflow-improvement-feedback', 'workflow-test-method-feedback']:
            validator = self.latest_feedback_schema('software-development.' + workflow)
            for outcome in ['accepted', 'rejected', 'blocked', 'inconclusive', 'adopted_use_failed']:
                with self.subTest(workflow=workflow, outcome=outcome):
                    validator.validate({
                        'request_id': 'original-improvement-request', 'outcome': outcome,
                        'adoption': None, 'use_receipt': None, 'verification': [],
                        'last_feedback': {'reason': 'missing_metering'}, 'delivery_receipt': None,
                    })

    def test_missing_and_invented_outcomes_remain_invalid(self):
        for workflow in ['workflow-improvement-feedback', 'workflow-test-method-feedback']:
            validator = self.latest_feedback_schema('software-development.' + workflow)
            for value in [{'outcome': 'blocked'}, {'request_id': 'original'},
                          {'request_id': 'original', 'outcome': 'success'}]:
                with self.subTest(workflow=workflow, value=value):
                    self.assertFalse(validator.is_valid(value))

    def test_factory_catalog_publishes_only_current_result_contract(self):
        results = [source for source in self.sources
                   if source['identity'] == 'software-development.delivery-workflow-improvement-result']
        self.assertEqual([source['revision'] for source in results], [2])
        self.assertEqual(results[0]['data']['content_schema'], {
            'type': 'object', 'required': ['request_id', 'outcome'],
            'properties': {'request_id': {'type': 'string'},
                           'outcome': {'enum': ['accepted', 'rejected', 'blocked',
                                                'inconclusive', 'adopted_use_failed']}}
        })


if __name__ == '__main__':
    unittest.main()
