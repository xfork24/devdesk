"""The regression gate must fail on a slowdown and on anything it cannot read."""
import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

SCRIPT = Path(__file__).with_name("check_thresholds.py")
PROFILES = ("1x", "10x", "10x-20steps")
HOME = "warm | 左侧入口 | 工作总览"
HANDOFF = "workflow-handoffs/summary.json"
LIST_PATH = ["calls", "reads_large_history", "service.list_requests", "parallel", "p50_ms"]


def measured_run():
    """The files of one run_all.sh output that the gate reads, keyed by relative path."""
    client = {"p50_ms": 10.0, "p95_ms": 20.0}
    files = {
        "service-calls/summary.json": {"calls": {
            "closed_loop": {"1": {"client": dict(client)}, "4": {"client": dict(client)}},
            "reads_large_history": {"service.list_requests": {"parallel": {"p50_ms": 5.0}}},
        }},
        HANDOFF: {"p95_ms": 21},
        "navigation/browser/summary.json": {
            HOME: {"loaded": {"p95_ms": 200.0}, "legacy_loaded": {"p95_ms": 200.0}},
            "cold | 首屏": {"loaded": {"p95_ms": 900.0}},
        },
    }
    for profile in PROFILES:
        files[f"mixed-load-{profile}/summary.json"] = {
            "read": {"p95_ms": 15.0},
            "write": {"p95_ms": 80.0},
            "dependency_accept_to_dispatch": {"p50_ms": 300},
        }
    return files


def write_run(directory, files):
    for name, content in files.items():
        path = directory / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(json.dumps(content, ensure_ascii=False))
    return directory


BASELINE = [
    {"name": "list-requests-parallel", "file": "service-calls/summary.json",
     "path": LIST_PATH, "value": 5.0},
    {"name": "handoff-p95", "file": HANDOFF, "path": ["p95_ms"], "value": 21},
    {"name": "home-loaded", "file": "navigation/browser/summary.json",
     "path": [HOME, "loaded", "p95_ms"], "value": 200.0},
]


def finished_log(failed):
    return ("2026-12-24 05:00:00 start service-calls load=[1.0]\n"
            f"2026-12-24 05:30:00 finished failed={failed}\n")


class GateCase(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.baseline = self.root / "baseline.json"
        self.baseline.write_text(json.dumps(BASELINE, ensure_ascii=False))

    def script(self, *arguments):
        done = subprocess.run(
            [sys.executable, "-B", str(SCRIPT), *map(str, arguments),
             "--baseline", str(self.baseline)],
            capture_output=True, text=True, check=False,
        )
        return done.returncode, done.stdout + done.stderr

    def check(self, files):
        return self.script(write_run(self.root / "run", files))


class CheckTest(GateCase):
    def test_values_equal_to_baseline_pass(self):
        code, output = self.check(measured_run())
        self.assertEqual(code, 0, output)

    def test_a_metric_at_twice_the_baseline_fails_and_is_named(self):
        files = measured_run()
        files[HANDOFF]["p95_ms"] = 42
        code, output = self.check(files)
        self.assertEqual(code, 1, output)
        self.assertIn("handoff-p95", output)
        self.assertNotIn("home-loaded", output)

    def test_a_metric_at_exactly_one_and_a_half_times_passes(self):
        files = measured_run()
        files[HANDOFF]["p95_ms"] = 31.5
        code, output = self.check(files)
        self.assertEqual(code, 0, output)

    def test_a_missing_summary_file_fails(self):
        files = measured_run()
        del files["mixed-load-10x-20steps/summary.json"]
        code, output = self.check(files)
        self.assertEqual(code, 1, output)
        self.assertIn("mixed-load-10x-20steps/summary.json", output)

    def test_a_missing_baseline_metric_fails(self):
        files = measured_run()
        files["navigation/browser/summary.json"] = {
            "warm | 别的场景": {"loaded": {"p95_ms": 1.0}}}
        code, output = self.check(files)
        self.assertEqual(code, 1, output)
        self.assertIn("home-loaded", output)

    def test_a_table_metric_left_out_of_the_baseline_must_still_be_measured(self):
        files = measured_run()
        files["mixed-load-1x/summary.json"]["dependency_accept_to_dispatch"]["p50_ms"] = None
        code, output = self.check(files)
        self.assertEqual(code, 1, output)
        self.assertIn("mixed-load-1x.dependency_accept_to_dispatch.p50_ms", output)

    def test_a_missing_or_empty_baseline_fails(self):
        self.baseline.unlink()
        code, output = self.check(measured_run())
        self.assertEqual(code, 1, output)
        self.baseline.write_text("[]")
        code, output = self.script(self.root / "run")
        self.assertEqual(code, 1, output)


class MakeBaselineTest(GateCase):
    def setUp(self):
        super().setUp()
        self.baseline.unlink()

    def runs(self, *mutations):
        directories = []
        for index, mutate in enumerate(mutations):
            files = measured_run()
            mutate(files)
            directory = write_run(self.root / f"run-{index}", files)
            (directory / "run.log").write_text(finished_log(0))
            directories.append(directory)
        return directories

    def entries(self):
        return {entry["name"]: entry for entry in json.loads(self.baseline.read_text())}

    def test_writes_the_median_of_every_table_metric_and_warm_scene(self):
        def handoff(value):
            return lambda files: files[HANDOFF].update(p95_ms=value)

        runs = self.runs(handoff(24), handoff(20), handoff(22))
        code, output = self.script("--make-baseline", *runs)
        self.assertEqual(code, 0, output)
        entries = self.entries()
        self.assertEqual(entries["workflow-handoffs.p95_ms"]["value"], 22)
        self.assertEqual(
            entries["service-calls.reads_large_history.service.list_requests.parallel.p50_ms"]["path"],
            LIST_PATH)
        self.assertEqual(entries[f"navigation.{HOME}.loaded.p95_ms"]["value"], 200.0)
        # 4 closed loop, 1 list, 1 handoff, 2 per mixed profile, 1 warm scene.
        self.assertEqual(len(entries), 4 + 1 + 1 + 2 * len(PROFILES) + 1, sorted(entries))
        self.assertFalse([name for name in entries if "cold" in name or "legacy" in name
                          or "write" in name])
        code, output = self.script(runs[0])
        self.assertEqual(code, 0, output)

    def test_leaves_out_and_names_a_metric_that_is_too_noisy(self):
        def handoff(value):
            return lambda files: files[HANDOFF].update(p95_ms=value)

        code, output = self.script(
            "--make-baseline", *self.runs(handoff(20), handoff(20), handoff(31)))
        self.assertEqual(code, 0, output)
        self.assertNotIn("workflow-handoffs.p95_ms", self.entries())
        self.assertIn("workflow-handoffs.p95_ms", output)

    def test_writes_nothing_when_any_run_lacks_a_metric(self):
        def keep(files):
            pass

        def lose_scene(files):
            del files["navigation/browser/summary.json"][HOME]
            files["navigation/browser/summary.json"]["warm | 别的场景"] = {
                "loaded": {"p95_ms": 1.0}}

        code, output = self.script("--make-baseline", *self.runs(keep, lose_scene, keep))
        self.assertEqual(code, 1, output)
        self.assertIn(HOME, output)
        self.assertFalse(self.baseline.exists())

    def refuses(self, spoil):
        runs = self.runs(*[lambda files: None] * 3)
        spoil(runs[1] / "run.log")
        code, output = self.script("--make-baseline", *runs)
        self.assertEqual(code, 1, output)
        self.assertIn(str(runs[1]), output)
        self.assertNotIn(str(runs[0]), output)
        self.assertFalse(self.baseline.exists())

    def test_refuses_a_run_whose_steps_failed(self):
        # Every summary file is there: benchmarks write them even when they fail.
        self.refuses(lambda log: log.write_text(finished_log(1)))

    def test_refuses_a_run_that_did_not_finish(self):
        self.refuses(lambda log: log.write_text(
            finished_log(0) + "2026-12-24 05:31:00 start lifecycle load=[1.0]\n"))

    def test_refuses_a_run_without_a_log(self):
        self.refuses(lambda log: log.unlink())


if __name__ == "__main__":
    unittest.main()
