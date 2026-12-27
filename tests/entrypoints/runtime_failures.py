"""What a failed step does to its request: nothing technical ends it, and a refusal says why."""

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
    with scene(args) as pool:
        pool.start("control")
        pool.start("runtime")
        rid = pool.submit(f"until {int(time.time() * 1000) + 19000}")
        held = until(
            lambda: pool.rpc("get", request_id=rid).get("last_step_error"), 40
        )
        assert held["code"] == "domain_worker_timeout" and held["retryable"], held
        assert held["message"] and held["step"] == 0, held
        row = pool.settled(rid)
        assert row["status"] == "completed" and not row.get("last_step_error"), row
        assert not pool.row(rid).get("lease_losses_total")


def docker(args):
    """AK-04, AH-05: requests of a node without Docker wait, or go to a healthy one."""
    door = DockerDoor()
    with scene(args) as pool:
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


CASES = {
    "refusals": refusals,
    "timeout": timeout,
    "docker": docker,
    "capacity": capacity,
}

if __name__ == "__main__":
    main(__doc__, CASES)
