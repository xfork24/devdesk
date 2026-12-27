"""Several requests at once in one Runtime: they overlap, and what ends one spares the others."""

import signal
import time

from domain_runtime import until
from runtime_pool import crash, stop
from runtime_scenes import DockerDoor, customize, main, scene

PLACES = 4


def turns(pool, rid):
    """When each execution of the request began and ended, with its node."""
    found = []
    for event in pool.timeline(rid):
        if event["type"] == "request.started":
            found.append([event["node"], event["time_ms"], None])
        elif found and found[-1][2] is None:
            found[-1][2] = event["time_ms"]
    return found


def overlap(spans):
    """The largest number of executions at one moment."""
    edges = [(a, 1) for _, a, _ in spans] + [(b, -1) for _, _, b in spans]
    most = now = 0
    for _, step in sorted(edges):
        now += step
        most = max(most, now)
    return most


def running(pool, rids):
    return all(pool.row(rid)["status"] == "running" for rid in rids)


def together(args):
    """Requests with a slow handler run side by side, and no more of them than there are places."""
    with scene(args, parallel_requests=PLACES) as pool:
        pool.start("control")
        pool.start("runtime")
        pool.settled(pool.submit("plain warm"))
        rids = [pool.submit("slow 1500") for _ in range(2 * PLACES)]
        for rid in rids:
            assert pool.settled(rid)["status"] == "completed"
        spans = [turn for rid in rids for turn in turns(pool, rid)]
        assert len(spans) == len(rids), spans
        assert overlap(spans) == PLACES, spans


def declared(args):
    """The number a package allows for its service counts even where the process has more places."""

    def two(package, manifest):
        customize(package, manifest)
        manifest["services"][0]["limits"] = {"concurrency": 2}

    with scene(args, change=two, parallel_requests=PLACES) as pool:
        pool.start("control")
        pool.start("runtime")
        rids = [pool.submit("slow 1000") for _ in range(PLACES)]
        for rid in rids:
            assert pool.settled(rid)["status"] == "completed"
        assert overlap([turn for rid in rids for turn in turns(pool, rid)]) == 2


def isolated(args):
    """One request is taken away. Its handler ends at once and the others never notice."""
    with scene(args, parallel_requests=PLACES, lease_ms=12000) as pool:
        pool.start("control")
        pool.start("runtime")
        lost = pool.submit("slow 12000")
        kept = [pool.submit("slow 6000") for _ in range(PLACES - 1)]
        until(lambda: running(pool, [lost, *kept]))
        pool.edit(
            f"""UPDATE runtime_record SET body=body||'{{"node":"elsewhere","epoch":100}}'
                WHERE kind='request' AND key='{lost}'"""
        )
        # Its place is free again long before its handler would have ended.
        extra = pool.submit("plain next")
        assert pool.settled(extra, 8)["status"] == "completed"
        for rid in kept:
            assert pool.settled(rid)["status"] == "completed"
            assert len(turns(pool, rid)) == 1
            assert pool.row(rid).get("lease_losses_total") is None
        assert pool.row(lost)["node"] == "elsewhere"
        # After the lease of the other holder it goes on here.
        assert pool.settled(lost)["status"] == "completed"


def ended(args):
    """An orderly stop finishes or gives back every request. A crash costs each one lease."""
    with scene(args, parallel_requests=PLACES, stop_grace_ms=1000) as pool:
        pool.start("control")
        first = pool.start("runtime")
        rids = [pool.submit("slow 4000") for _ in range(PLACES)]
        until(lambda: running(pool, rids))
        second = pool.start("runtime")
        first.send_signal(signal.SIGTERM)
        assert first.wait(timeout=20) == 0
        for rid in rids:
            assert pool.settled(rid)["status"] == "completed"
            assert pool.row(rid).get("lease_losses_total") is None
        rids = [pool.submit("slow 4000") for _ in range(PLACES)]
        until(lambda: running(pool, rids))
        crash(second)
        pool.start("runtime")
        for rid in rids:
            assert pool.settled(rid)["status"] == "completed"
            assert pool.row(rid)["lease_losses_total"] == 1


def broken(args):
    """Docker goes away under several requests: all of them wait and then go on by themselves."""
    door = DockerDoor()
    door.open()
    with scene(args, parallel_requests=PLACES) as pool:
        pool.start("control")
        with door.used():
            runtime = pool.start("runtime")
        rids = [pool.submit("steps 400") for _ in range(PLACES)]
        until(lambda: running(pool, rids))
        door.close()

        def unusable():
            return "no_usable_node" in pool.rpc("health", "admin")["alerts"]

        until(unusable, 60)
        time.sleep(1)
        assert runtime.poll() is None
        assert all(pool.row(rid)["status"] == "queued" for rid in rids)
        door.open()
        for rid in rids:
            assert pool.settled(rid, 120)["status"] == "completed"
        assert not unusable()
        stop(runtime)
        door.close()


if __name__ == "__main__":
    main(
        __doc__,
        {
            "together": together,
            "declared": declared,
            "isolated": isolated,
            "ended": ended,
            "broken": broken,
        },
    )
