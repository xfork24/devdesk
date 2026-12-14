"""Offline checks for the release trial. No Host, provider, Keychain or model is contacted."""

import tempfile
import unittest
from pathlib import Path
from unittest.mock import Mock, patch
from uuid import uuid4

import rsi
import rsi_accounting
import rsi_credentials
import rsi_decision
import rsi_dispatch
import rsi_p5


class Accounting(unittest.TestCase):
    def setUp(self):
        self.turns = [
            {
                "turn_id": str(i),
                "unknown_reason": reason,
                "pricing": {"currency": "USD"} if i == 0 else None,
                "calls": [
                    {
                        "valid": True,
                        "cost_micros": 5 if i == 0 else None,
                        "usage": {
                            "last": {
                                "totalTokens": 10,
                                "inputTokens": 8,
                                "outputTokens": 2,
                                "cachedInputTokens": 3,
                                "reasoningOutputTokens": None,
                            }
                        },
                    }
                ]
                if i != 2
                else [],
            }
            for i, reason in enumerate([None, "price_unavailable", "usage_unreported"])
        ]
        self.totals = {
            "turn_count": 3,
            "observed_calls": 2,
            "known_tokens": 20,
            "unknown_cost_turns": 2,
            "unknown_usage_turns": 1,
            "known_micros_by_currency": {"USD": 5},
        }
        self.first = {
            "turns": self.turns[:1],
            "next_cursor": {"proof": "example"},
            "scope_totals": self.totals,
            "project_id": "p",
        }
        self.last = {**self.first, "turns": self.turns[1:], "next_cursor": None}

    def ledger(self, second):
        client = Mock(project="p")
        client.rpc.side_effect = [self.first, second]
        result = rsi_accounting.ledger(client)
        self.assertEqual(
            client.rpc.call_args.args[1]["cursor"], self.first["next_cursor"]
        )
        return result

    def test_partial_rates_never_report_a_total_price(self):
        rows, summary = self.ledger(self.last)
        self.assertEqual(len(rows), 3)
        self.assertEqual(summary["priced_calls"], 1)
        self.assertIsNone(summary["cost_micros_by_currency"])
        self.assertEqual(summary["cache_write_input_tokens"], 0)
        self.assertEqual(summary["cached_input_tokens"], 6)

    def test_mixed_project_snapshot_replay_and_lost_page_are_rejected(self):
        for invalid in [
            {"project_id": "other"},
            {"scope_totals": {}},
            {"turns": self.turns},
            {"turns": []},
        ]:
            with self.assertRaises(ValueError):
                self.ledger({**self.last, **invalid})

    def test_different_ledger_provider_stays_visible(self):
        client = Mock(project="p")
        records = {
            "agent": {"capability_ref": "cap", "role_ref": "role"},
            "cap": {"model_ref": "model", "harness_ref": "adapter", "tools": []},
            "model": {"data": {"model": "glm", "provider": "zai-coding-cn"}},
            "adapter": {"data": {"provider": "opencode", "runtime_version": "1"}},
        }
        runtime = {
            "model": "glm",
            "agent_configuration": {
                "agent_revision_id": "agent",
                "model_revision_id": "model",
                "harness_revision_id": "adapter",
                "model_provider": "opencode-zai-coding-cn",
                "model_parameters": {},
                "tool_revisions": [],
            },
            "installation": {
                "id": "h",
                "artifact": {},
                "key": {"provider": "opencode", "version": "1"},
            },
        }

        def rpc(method, params):
            if method == "query.session":
                return {
                    "session": {
                        "project_id": "p",
                        "agent": "agent",
                        "runtime_binding": runtime,
                    }
                }
            [ref] = params["refs"]
            return {"records": [{"id": ref, "immutable": True, **records[ref]}]}

        client.rpc.side_effect = rpc
        for turn in self.turns:
            turn.update(
                session_id="s",
                role_ref="role",
                agent="agent",
                harness="h",
                model="glm",
                model_revision_id="model",
                provider="zai-coding-cn",
            )
        with patch.object(
            rsi_accounting, "ledger", return_value=(self.turns, self.totals)
        ):
            report = rsi_accounting.account(client)
        binding = report["sessions"]["s"]
        self.assertEqual(binding["mismatches"], ["ledger.provider"])
        self.assertNotEqual(binding["provider"], binding["ledger_provider"])
        self.assertEqual(binding["declared_provider"], report["turns"][0]["provider"])


class Trials(unittest.TestCase):
    def test_followup_requires_matching_prior_rejection_and_no_carried_over_answers(
        self,
    ):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            rows = [
                {
                    "run_id": f"test-{i}",
                    "candidate": i >= 15,
                    "passed": i % 15 >= 6,
                    "internally_consistent": True,
                    "value": {"rule_prefix": "-", "extra_check": False},
                }
                for i in range(30)
            ]
            decision = {
                "request": "request-id",
                "candidate_digest": "digest",
                "feedback_digest": "feedback",
                "candidate_skill_delivered_unchanged": 15,
            }
            prior = {
                **decision,
                "role": "engineer",
                "status": "finished",
                "outcome": "rejected",
                "evaluation": {"reason": "candidate_regression"},
                "candidate": {"body": "without condition"},
                "selection_after": None,
                "feedback": {"digest": "feedback"},
                "pairs": {
                    "baseline_verification": rows[:15],
                    "verification": rows[15:],
                },
            }
            rsi.write(root / "result.json", prior)
            rsi.write(root / "diagnosis.json", decision)
            rsi.write(root / "observations.json", rows)
            feedback = rsi_p5.rejection_feedback(root)
            self.assertEqual(feedback["candidate_digest"], decision["candidate_digest"])
            for answer in ("G", "H11", "SKIPPED", "extra_check", "current_target"):
                self.assertNotIn(answer, feedback["message"])
            rows[-1]["run_id"] = rows[0]["run_id"]
            rsi.write(root / "observations.json", rows)
            with self.assertRaises(AssertionError):
                rsi_p5.rejection_feedback(root)

    def test_engineering_keeps_all_checks_and_does_not_disclose_rule(self):
        cases = rsi.verification_cases("engineer")
        self.assertNotIn("大写 G", rsi_decision.INSTRUCTIONS)
        for i, code in enumerate(("G17", "G44", "M16", "X23", "H11")):
            row = cases[i]
            self.assertEqual(row["inputs"], rsi.scenario("engineer", code))
            result = rsi.expected_result("engineer", code, i < 2, structured=True)
            self.assertEqual(len(row["checks"]), 6)
            self.assertEqual(
                {check["pointer"][1:]: check["equals"] for check in row["checks"]},
                result,
            )
            receipt = {**result, "rule_prefix": "G"}
            self.assertTrue(rsi_decision.consistent(receipt, code, "G"))
            for key in ["matched", "extra_check"]:
                self.assertFalse(
                    rsi_decision.consistent(
                        {**receipt, key: not receipt[key]}, code, "G"
                    )
                )
        self.assertEqual(len(rsi_dispatch.verification_cases()), 5)


class Credentials(unittest.TestCase):
    def test_no_secret_read_for_unrelated_root_existing_binding_or_other_endpoint(self):
        with (
            tempfile.TemporaryDirectory() as directory,
            patch.object(rsi_credentials, "service", return_value="unused"),
            patch.object(rsi_credentials, "get_glm") as read_key,
        ):
            out = Path(directory)
            host = Mock(url="http://127.0.0.1:1234")
            scope = {"data_root": str(out / "data/core")}
            active = {
                "credential_version": {"revision": 0},
                "configured": False,
                "available": True,
                "storage": "macos_keychain",
                "provider_ref": "builtin-model-provider-zai-coding-cn:1",
            }
            for sequence in [
                [{"data_root": "unrelated"}],
                [scope, {**active, "configured": True}],
                [scope, active, {"records": [{"data": {"endpoint": "unrelated"}}]}],
            ]:
                host.rpc.side_effect = sequence
                with self.assertRaises(ValueError):
                    rsi_credentials.configure(
                        host,
                        out,
                        out / "private",
                        {"builtin-harness-dsh-multi-provider:3"},
                        [],
                    )
            read_key.assert_not_called()

    def test_cleanup_confines_deletes_to_isolated_receipts_and_checks_absence(self):
        with (
            tempfile.TemporaryDirectory() as directory,
            patch.object(rsi_credentials.sys, "platform", "darwin"),
        ):
            root = Path(directory).resolve()
            with (
                patch.object(rsi_credentials, "TRIALS", root),
                patch.object(rsi_credentials.subprocess, "run") as runner,
            ):
                out = root / "private"
                out.mkdir(mode=0o700)
                (out / "data/core").mkdir(parents=True)
                (out / "data/core/global.sqlite3").touch()
                service = rsi_credentials.service(out)
                account = f"dsh-zai-coding-cn-api-key-{uuid4()}"
                item = service + ":" + account
                for bad in ["another:" + account, service + ":existing", item[:-1]]:
                    with self.assertRaises(ValueError):
                        rsi_credentials.cleanup(out, [bad])
                (out / "ready.json").touch()
                with self.assertRaises(ValueError):
                    rsi_credentials.cleanup(out, [item])
                runner.assert_not_called()
                (out / "ready.json").unlink()
                runner.side_effect = [Mock(returncode=0), Mock(returncode=44)]
                rsi_credentials.cleanup(out, [item])
                self.assertEqual(
                    [c.args[0][1] for c in runner.call_args_list],
                    ["delete-generic-password", "find-generic-password"],
                )
                for c in runner.call_args_list:
                    self.assertEqual(c.args[0][2:], ["-s", service, "-a", account])


if __name__ == "__main__":
    unittest.main()
