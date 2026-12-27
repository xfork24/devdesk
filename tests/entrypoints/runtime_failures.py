"""What a failed step does to its request: nothing technical ends it, and a refusal says why."""

import time

from domain_runtime import until
from runtime_scenes import main, scene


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
    "capacity": capacity,
}

if __name__ == "__main__":
    main(__doc__, CASES)
