#!/usr/bin/env python3
"""A failed Rust test is named with its message where CI results are public.
python3 tests/entrypoints/test_cargo_test.py"""
import importlib.util
import unittest
from pathlib import Path

PATH = Path(__file__).resolve().parents[2] / "scripts/check/cargo-test.py"
spec = importlib.util.spec_from_file_location("cargo_test", PATH)
cargo_test = importlib.util.module_from_spec(spec)
spec.loader.exec_module(cargo_test)

OUTPUT = """running 3 tests
test store::kept ... ok
test store::late ... FAILED
test silent ... FAILED

failures:

---- store::late stdout ----

thread 'store::late' panicked at src/store.rs:458:9:
[12ms, 100%]

failures:
    silent
    store::late

test result: FAILED. 1 passed; 2 failed; 0 ignored""".splitlines()


class CargoTest(unittest.TestCase):
    def test_each_failure_keeps_its_own_message(self):
        found = cargo_test.failures(OUTPUT)
        self.assertEqual(set(found), {"store::late", "silent"})
        self.assertTrue(found["store::late"].endswith("src/store.rs:458:9:\n[12ms, 100%]"))
        self.assertEqual(found["silent"], "")

    def test_an_annotation_is_one_escaped_line(self):
        said = cargo_test.annotation("store::late", "a\n100%")
        self.assertEqual(said, "::error title=cargo test::store::late%0Aa%0A100%25")


if __name__ == "__main__":
    unittest.main()
