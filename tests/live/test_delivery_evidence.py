import json
import sqlite3
import unittest

from delivery_evidence import report


class DeliveryEvidence(unittest.TestCase):
    def setUp(self):
        self.db = sqlite3.connect(":memory:")
        self.addCleanup(self.db.close)
        self.db.execute("""CREATE TABLE governance_records (
            type TEXT, owner_project TEXT, id TEXT, definition_id TEXT, immutable INTEGER, data TEXT
        )""")
        self.rows = []
        self.steps = []

    def put(self, kind, data, definition="root", project="p"):
        self.db.execute(
            "INSERT INTO governance_records VALUES(?,?,?,?,1,?)",
            (kind, project, "root", definition, json.dumps(data)),
        )

    def execution(self, name, turns=1, **extra):
        for i in range(turns):
            self.rows.append(
                {
                    "turn_id": name + str(i),
                    "root_instance_id": "root",
                    "step_execution_id": name,
                    "session_id": "s-" + name,
                    "started": 12,
                    "finished": 18,
                    "timing": {"provider_observed_ms": 4, "tool_ms": 2},
                    "totals": {"unknown_usage_turns": 0, "unknown_cost_turns": 1},
                }
            )
        self.steps.append(
            dict(
                id=name,
                session_id="s-" + name,
                turn_id=self.rows[-1]["turn_id"],
                started=10,
                finished=21,
                status="completed",
                outputs={"x": "private"},
                agent_revision_id="a",
                **extra,
            )
        )

    def prepare(self):
        self.put("workflow_instance", {"steps": self.steps})
        return [
            {
                "project_id": "p",
                "scope_totals": {"turn_count": len(self.rows)},
                "turns": self.rows,
            }
        ]

    def test_retry_and_rework_have_distinct_evidence(self):
        self.execution("direct")
        self.execution("fixed")
        self.execution("resubmitted", 2)
        self.execution("declined")
        self.execution("redo", rework={"previous_execution_id": "declined"})
        self.put(
            "workflow_agent_output_format_repair",
            {"execution_id": "fixed", "turn_id": "fixed0"},
        )
        self.put(
            "workflow_repair_attempt",
            {
                "execution_id": "resubmitted",
                "phase": "output",
                "source_turn_id": "resubmitted0",
            },
        )
        self.put(
            "workflow_output_completion", {"turn_id": "resubmitted1"}, "resubmitted"
        )
        self.put(
            "workflow_human_decision",
            {
                "approved": False,
                "request": {
                    "operation": "workflow.step.accept",
                    "arguments": {"execution_id": "declined"},
                },
            },
        )
        self.put(
            "workflow_agent_output_format_repair",
            {"execution_id": "direct", "turn_id": "direct0"},
            project="other",
        )
        output = report(self.db, "p", "root", self.prepare())
        for key in (
            "first_pass",
            "format_edit_turns",
            "format_resubmissions_requested",
            "merged_replies",
            "delivery_rejected",
            "business_rework",
        ):
            self.assertEqual(output["counts"][key], 1, key)
        self.assertEqual(output["counts"]["accepted"], 4)
        self.assertNotIn("private", json.dumps(output))
        row = output["attempts"][0]
        self.assertEqual(row["dispatch_to_first_turn_ms"], 2)
        self.assertEqual(row["terminal_to_step_ms"], 3)
        self.assertTrue(row["turns"][0]["unknown_cost"])
        self.assertIsNone(row["turns"][0]["known_micros_by_currency"])

    def test_second_page_is_counted_once_and_cursor_must_advance(self):
        self.execution("a")
        self.execution("b")
        self.execution("c")
        page = self.prepare()[0]
        pages = [
            dict(page, turns=[turn], next_cursor=cursor)
            for turn, cursor in zip(self.rows, ["one", "two", None], strict=True)
        ]
        self.assertEqual(report(self.db, "p", "root", pages)["counts"]["accepted"], 3)
        pages[1]["next_cursor"] = "one"
        with self.assertRaisesRegex(ValueError, "cursor"):
            report(self.db, "p", "root", pages)

    def test_missing_late_foreign_and_duplicate_turns_fail_closed(self):
        self.execution("a")
        pages = self.prepare()
        with self.assertRaises(ValueError):
            report(self.db, "other", "root", pages)
        pages[0]["next_cursor"] = "more"
        with self.assertRaises(ValueError):
            report(self.db, "p", "root", pages)
        del pages[0]["next_cursor"]
        pages[0]["turns"].append(dict(self.rows[0]))
        with self.assertRaisesRegex(ValueError, "repeated"):
            report(self.db, "p", "root", pages)
        pages[0]["turns"].pop()
        self.put("workflow_output_completion", {"turn_id": "late"}, "a")
        with self.assertRaisesRegex(ValueError, "missing turn"):
            report(self.db, "p", "root", pages)


if __name__ == "__main__":
    unittest.main()
