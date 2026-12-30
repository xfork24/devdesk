"""What a failed step does to its request: nothing technical ends it, and a refusal says why."""

import json
import os
import time

from domain_runtime import until
from runtime_pool import stop
from runtime_scenes import DockerDoor, main, scene


def refusals(args):
    """AK-02: the caller reads the service's own reason, and no detail of the platform."""
    with scene(args) as pool:
        pool.start("control")
        pool.start("runtime")
        expected = {
            "refuse": ("domain_handler_rejected", "到货日期无效"),
            "fail": ("domain_service_rejected", "供应商已停用"),
            "crash": ("domain_handler_rejected", None),
            "illegal": ("invalid_params", None),
        }
        asked = {verb: pool.submit(verb) for verb in expected}
        for verb, (code, message) in expected.items():
            row = pool.settled(asked[verb])
            assert (row["status"], row["error"]["code"]) == ("failed", code), row
            assert row["error"]["message"] and row["error"]["step"] == 0, row
            if message:
                assert row["error"]["message"] == message, row
            assert "secret" not in str(row), row
        assert (
            pool.rpc("get", request_id=asked["refuse"])["error"]["handler_code"]
            == "invalid_arrival"
        )


def timeout(args):
    """AK-04: a call cut off at its limit runs again and completes by itself."""
    # The time limit of the handler is tested here, not a lease that a busy machine renews late.
    with scene(args, lease_ms=15000) as pool:
        pool.start("control")
        pool.start("runtime")
        # The handler works until a fixed time. Its first call has to start more than its limit
        # of 15 seconds before that, also when a cold worker is slow to come up.
        pool.settled(pool.submit("plain"), 60)
        rid = pool.submit(f"until {int(time.time() * 1000) + 27000}")
        held = until(
            lambda: pool.rpc("get", request_id=rid).get("last_step_error"), 60
        )
        assert held["code"] == "domain_worker_timeout" and held["retryable"], held
        assert held["message"] and held["step"] == 0, held
        row = pool.settled(rid, 60)
        assert row["status"] == "completed" and not row.get("last_step_error"), row
        assert not pool.row(rid).get("lease_losses_total")


def docker(args):
    """AK-04, AH-05: requests of a node without Docker wait, or go to a healthy one."""
    door = DockerDoor()
    with scene(args, lease_ms=15000) as pool:
        pool.start("control")
        with door.used():
            pool.start("runtime")
        asked = [pool.submit(f"plain {n}") for n in range(5)]

        def alarmed():
            health = pool.rpc("health", "admin")
            return "node_unusable" in health["alerts"] and health

        health = until(alarmed)
        (broken,) = health["runtimes"]
        assert broken["code"] == "docker_daemon_unavailable" and broken["message"], broken
        assert "no_usable_node" in health["alerts"], health["alerts"]
        time.sleep(3)
        # Nothing was claimed, so nothing had to be given back or counted.
        for rid in asked:
            row = pool.row(rid)
            assert (row["status"], row["epoch"]) == ("queued", 0), row
        good = pool.start("runtime")
        asked.append(pool.submit("plain later"))
        for rid in asked:
            assert pool.settled(rid, 90)["status"] == "completed"
            assert pool.row(rid)["node"] != broken["node"], pool.row(rid)
        health = pool.rpc("health", "admin")
        assert "node_unusable" in health["alerts"], health
        assert "no_usable_node" not in health["alerts"], health
        # The same node returns by itself, loses Docker in the middle of a step, and returns.
        stop(good)
        door.open()
        rid = pool.submit("slow 6000")
        until(lambda: pool.row(rid)["status"] == "running", 40)
        time.sleep(2)
        door.close()
        held = until(lambda: pool.rpc("get", request_id=rid).get("last_step_error"), 40)
        assert held["code"] == "docker_daemon_unavailable", held
        assert held["retryable"] and "Docker" in held["message"], held
        door.open()
        assert pool.settled(rid, 90)["status"] == "completed"
        assert pool.row(rid)["node"] == broken["node"]
        assert not pool.row(rid).get("lease_losses_total")
        until(lambda: not {"node_unusable"} & set(pool.rpc("health", "admin")["alerts"]))


def capacity(args):
    """AK-03: waiting for a place in OCR has no last attempt."""
    with scene(args) as pool:
        pool.start("control")
        pool.start("runtime")
        file = pool.upload()
        first = pool.settled(pool.submit("read", files=[file]))
        assert first["status"] == "completed", first
        hold = """UPDATE runtime_record SET body=jsonb_set(body,'{slots}',%s)
                  WHERE kind='meta' AND key='ocr.quota'"""
        until_ms = int(time.time() * 1000) + 3600_000
        pool.edit(
            hold
            % f"""'{{"other":{{"provider":"ocr.local/1","in_flight_until":{until_ms}}}}}'"""
        )
        rid = pool.submit("read", files=[file])
        held = until(lambda: pool.rpc("get", request_id=rid).get("last_step_error"))
        assert held["code"] == "ocr_busy", held
        # Far beyond any count of attempts a platform could have chosen.
        pool.edit(
            f"""UPDATE runtime_record SET body=body||'{{"deferrals":500}}',due=0
                WHERE kind='request' AND key='{rid}'"""
        )
        until(lambda: pool.row(rid)["deferrals"] > 500)
        assert pool.row(rid)["status"] == "queued"
        assert "step_retrying" in pool.rpc("health", "admin")["alerts"]
        pool.edit(hold % "'{}'")
        row = pool.settled(rid)
        assert row["status"] == "completed" and row["result"]["text"] == "读数 42", row
        assert "deferrals" not in pool.row(rid) and pool.calls() == 2


def occupied(args):
    """AK-03: with one place in OCR the second request waits for the first, then completes by itself."""
    held = int(os.environ.get("DEVDESK_OCR_HELD_SECONDS", "12"))
    with scene(args) as pool:
        pool.cfg["ocr"] = {"enabled": True, "concurrency": 1, "budget_micros": 0}
        (pool.sdk / "delay").write_text(str(held))
        pool.start("control")
        # Two Runtimes: the second request is refused its place by the quota, not by a busy worker.
        pool.start("runtime")
        pool.start("runtime")
        # Eight images in one call: the time a call may take grows with what it reads.
        files = [pool.upload() for _ in range(8)]
        first = pool.submit("read", files=files)
        until(lambda: pool.calls() == 1)
        second = pool.submit("read", files=files)
        waiting = until(lambda: pool.rpc("get", request_id=second).get("last_step_error"))
        assert waiting["code"] == "ocr_busy", waiting
        assert pool.calls() == 1 and pool.rpc("get", request_id=first)["status"] == "running"
        for rid in (first, second):
            row = pool.settled(rid, held + 60)
            assert row["status"] == "completed" and row["result"]["text"] == "读数 42", row
        assert pool.calls() == 2, "a request was recognised twice"


def blocked(args):
    """A stopped request says why and who has to act; an administrator ends or resumes it."""
    with scene(args) as pool:
        policy = pool.root / "withdrawals.json"
        policy.touch(mode=0o600)

        def withdraw(*digests):
            policy.write_text(json.dumps({"version": 1, "digests": digests}))

        withdraw()
        pool.cfg["withdrawals_file"] = str(policy)
        pool.start("control")
        pool.start("runtime")
        asked = [pool.submit("slow 3000") for _ in range(2)]
        until(lambda: pool.row(asked[0])["status"] == "running")
        withdraw(pool.cfg["digest"])
        first, second = (pool.settled(rid) for rid in asked)
        for row in (first, second):
            assert row["status"] == "blocked", row
            assert row["handling"]["code"] == "execution_denied", row
            assert row["handling"]["responsible"] == "operator", row
            assert [a["action"] for a in row["handling"]["actions"]] == ["resume", "cancel"]
        health = pool.rpc("health", "admin")
        assert "blocked_request" in health["alerts"], health
        listed = {row["request_id"]: row["handling"] for row in health["blocked_requests"]}
        assert listed == {row["request_id"]: row["handling"] for row in (first, second)}

        def order(row, action, reason="授权已核对", key="one"):
            return {
                "request_id": row["request_id"],
                "revision": row["revision"],
                "action": action,
                "reason": reason,
                "command_id": f"{action}-{key}",
            }

        def refused(role, code, **params):
            try:
                pool.rpc("resolve", role, **params)
            except AssertionError as error:
                assert code in str(error), error
            else:
                raise AssertionError(f"{role} was not refused: {params}")

        refused("requester", "denied", **order(first, "resume"))
        refused("admin", "invalid_params", **order(first, "resume", ""))
        stale = {**order(first, "resume"), "revision": first["revision"] - 1}
        refused("admin", "stale", **stale)
        # Resumed too early it stops again for the same reason.
        pool.rpc("resolve", "admin", **order(first, "resume"))
        again = until(
            lambda: (r := pool.settled(asked[0]))["revision"] > first["revision"] + 1 and r
        )
        assert again["status"] == "blocked", again
        withdraw()
        command = order(again, "resume", key="two")
        resumed = pool.rpc("resolve", "admin", **command)
        assert resumed["status"] == "queued" and resumed["handling"] is None, resumed
        assert pool.rpc("resolve", "admin", **command) == resumed
        assert pool.settled(asked[0])["status"] == "completed"
        ended = pool.rpc("resolve", "admin", **order(second, "cancel", "客户已撤回"))
        assert ended["status"] == "cancelled", ended
        history = pool.archive(asked[0])["events"]
        assert [e["type"] for e in history].count("request.resumed") == 2
        notes = history[-1]["checkpoint"]["resolutions"]
        assert [n["by"] for n in notes] == ["admin", "admin"], notes
        assert notes[1]["code"] == "execution_denied" and notes[1]["reason"], notes
        kept = pool.rpc("diagnostics", "admin", request_id=asked[1])["resolutions"]
        assert kept[0]["action"] == "cancel" and kept[0]["reason"] == "客户已撤回", kept


CASES = {
    "refusals": refusals,
    "timeout": timeout,
    "docker": docker,
    "capacity": capacity,
    "occupied": occupied,
    "blocked": blocked,
}

if __name__ == "__main__":
    main(__doc__, CASES)
