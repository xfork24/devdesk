"""Two endpoints over one Postgres scope. Measure execution intervals in DB time."""

import json
from concurrent.futures import ThreadPoolExecutor

from domain_runtime import until
from runtime_pool import post, stop


def capacity(pool):
    pool.start("control")
    urls = [pool.url]
    pool.start("control")
    urls.append(pool.url)
    for count in (1, 4):

        def submit(i, count=count):
            params = dict(
                pool.scope, request_key=f"load-{count}-{i}", input={"title": str(i)}
            )

            def call(url):
                return post(
                    url,
                    pool.tokens["requester"],
                    "/rpc",
                    {"method": "service.submit", "params": params},
                )["result"]

            receipt = call(urls[i % 2])
            assert call(urls[1 - i % 2]) == receipt
            return receipt["request_id"]

        with ThreadPoolExecutor(8) as executor:
            keys = list(executor.map(submit, range(100)))
        assert len(set(keys)) == 100
        workers = [pool.start("runtime") for _ in range(count)]

        def wait(key, keys=keys):
            def poll():
                v = pool.rpc("get", request_id=key)
                assert v["status"] != "failed", v
                return v if v["status"] == "completed" else None

            result = until(poll, seconds=300)
            events = pool.rpc("events", "admin", request_id=key)
            assert [e["type"] for e in events] == [
                "request.accepted",
                "request.started",
                "request.completed",
            ], events
            assert result["result"]["title"] == str(keys.index(key))
            return events

        with ThreadPoolExecutor(4) as executor:
            runs = list(executor.map(wait, keys))
        for proc in workers:
            stop(proc)
        nodes = {r[1]["node"] for r in runs}
        assert len(nodes) == count
        waiting = sorted(r[1]["time_ms"] - r[0]["time_ms"] for r in runs)
        duration = max(r[-1]["time_ms"] for r in runs) - min(
            r[1]["time_ms"] for r in runs
        )
        overlap = max(
            sum(s[1]["time_ms"] <= r[1]["time_ms"] < s[-1]["time_ms"] for s in runs)
            for r in runs
        )
        assert overlap == count, overlap
        report = {
            "count": count,
            "overlap": overlap,
            "per_second": 100000 / duration,
            "p50_queue_ms": waiting[49],
            "p95_queue_ms": waiting[94],
            "p99_queue_ms": waiting[98],
        }
        print(report, flush=True)
        (pool.out / f"capacity-{count}.json").write_text(
            json.dumps(dict(report, events=runs))
        )
