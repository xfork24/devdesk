"""The phases of cluster_load.py: what they ask for, and when the requests are sent."""
import argparse
import threading
import time
import unittest

import cluster_load


class Pool:
    def __init__(self, answer=0.0):
        self.answer, self.sent, self.lock = answer, [], threading.Lock()

    def submit(self, title):
        with self.lock:
            self.sent.append((time.monotonic(), title))
        time.sleep(self.answer)


class Phases(unittest.TestCase):
    def test_a_rate_or_a_number(self):
        self.assertEqual(cluster_load.phase("idle:1:300"), cluster_load.Phase("idle", 300, 1.0, "plain"))
        self.assertEqual(cluster_load.phase("long:0.5:60:steps 20"), cluster_load.Phase("long", 30, 0.5, "steps 20"))
        self.assertEqual(cluster_load.phase("burst:200"), cluster_load.Phase("burst", 200, 0, "plain"))
        self.assertEqual(cluster_load.phase("burst:3:steps 400"), cluster_load.Phase("burst", 3, 0, "steps 400"))

    def test_nothing_to_do_is_refused(self):
        for text in ("idle:0:300", "burst:0", "burst:many"):
            with self.assertRaises(argparse.ArgumentTypeError):
                cluster_load.phase(text)

    def test_slow_answers_do_not_slow_the_load(self):
        pool = Pool(answer=0.3)
        begun = time.monotonic()
        late = cluster_load.offer(pool, cluster_load.Phase("open", 20, 50.0, "plain"))
        self.assertEqual(len(pool.sent), 20)
        self.assertLess(max(at for at, _ in pool.sent) - begun, 0.6)
        self.assertLess(max(late), 200)


if __name__ == "__main__":
    unittest.main()
