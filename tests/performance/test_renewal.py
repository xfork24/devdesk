"""A replacement chain starts late enough that the load stays at its four chains."""
import unittest

from joint_frontends import renew_at


class RenewAtTest(unittest.TestCase):
    def test_long_chains_keep_their_eight_step_overlap(self):
        self.assertEqual(renew_at(256), 8)

    def test_short_chains_are_replaced_only_near_their_end(self):
        self.assertEqual(renew_at(20), 4)

    def test_the_threshold_never_drops_below_four_steps(self):
        # On an idle machine the last three of twenty steps can finish in 0.4 s,
        # sooner than the replacement is selected.
        self.assertEqual(renew_at(2), 4)


if __name__ == "__main__":
    unittest.main()
