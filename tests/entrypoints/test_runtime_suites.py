#!/usr/bin/env python3
"""Every runtime scenario belongs to a group, so that none is silently left out of CI."""
from pathlib import Path
import re
import runpy
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[2]
SUITES = runpy.run_path(str(ROOT / 'scripts/check/runtime-suites.py'))


class NodeIdentity(unittest.TestCase):
    def test_recycled_port_does_not_reuse_a_previous_node(self):
        runtime = runpy.run_path(str(ROOT / 'tests/entrypoints/domain_runtime.py'))
        with patch('socket.socket') as create:
            sock = create.return_value.__enter__.return_value
            sock.getsockname.side_effect = [('127.0.0.1', n) for n in (47749, 47749, 47751)]
            self.assertEqual(runtime['port'](), 47749)
            self.assertEqual(runtime['port'](), 47751)


class EventFeed(unittest.TestCase):
    def test_each_probe_can_span_several_pages_including_hidden_events(self):
        from runtime_ha import drain_feed

        class Feed:
            cursor = 0
            pages = []

            def next(self):
                if self.cursor == len(self.pages):
                    return []
                self.cursor += 1
                return self.pages[self.cursor - 1]

        edge, delivered = Feed(), set()
        for i in range(2401):
            edge.pages.extend([[{"type": "request.accepted"}], [],
                               [{"type": "request.completed", "request_id": i}]])
            self.assertTrue(drain_feed(edge, delivered))
        self.assertEqual(delivered, set(range(2401)))
        edge.pages.append(edge.pages[-1])
        with self.assertRaises(AssertionError):
            drain_feed(edge, delivered)


class Registration(unittest.TestCase):
    def test_every_letter_has_a_group(self):
        source = (ROOT / 'tests/entrypoints/domain_runtime.py').read_text()
        dispatch = re.findall(r'args\.suite (?:==|!=) "([A-Z]+)"', source)
        for group in re.findall(r'args\.suite in \(([^)]*)\)', source):
            dispatch += re.findall(r'"([A-Z]+)"', group)
        known = set(SUITES['LETTERS']) | {n for n in SUITES['MANUAL'] if not n.endswith('.py')}
        self.assertEqual(set(dispatch), known)
        self.assertFalse(set(SUITES['LETTERS']) & set(SUITES['MANUAL']))

    def test_every_script_has_a_group(self):
        scripts = {
            path.name for path in (ROOT / 'tests/entrypoints').glob('runtime_*.py')
            if '__main__' in path.read_text()
        }
        registered = {command[0] for _, command, _ in SUITES['SCRIPTS'].values()}
        registered |= {n for n in SUITES['MANUAL'] if n.endswith('.py')} | set(SUITES['HELPERS'])
        self.assertEqual(scripts, registered)

    def test_the_workflow_runs_both_groups(self):
        workflow = (ROOT / '.github/workflows/runtime.yml').read_text()
        named = set(re.findall(r'^\s+suites: (.+)$', workflow, re.M))
        run = {name for row in named for name in row.split()}
        expected = set(SUITES['names']('commit')) | set(SUITES['names']('nightly'))
        self.assertEqual(run, expected)


if __name__ == '__main__':
    unittest.main()
