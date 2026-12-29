#!/usr/bin/env python3
"""Scheduling latency of the production cluster, from the events it records for every request.

  cluster_latency.py --container CONTAINER [--after CURSOR] [--slots N] [--json]
  cluster_latency.py --events window.jsonl        a window saved with --save

accepted_to_started  the request was accepted -> a Runtime began it
between_steps        a step left it queued, or what it waited for arrived -> a Runtime went on with it.
                     A step that asked to wake later is due only at that time.
commit_to_commit     two steps that followed each other in one run. The Runtime goes on at once and records
                     no start, so this holds the execution of the second step too: an upper bound.
completion           accepted -> completed

Take CURSOR from `SELECT cursor FROM runtime_authority` before the load. All times are those of the
database clock. A request without its end is an error: leaving it out would hide the slowest ones."""
import argparse
import bisect
import json
import math
import subprocess
import sys
from collections import Counter, defaultdict
from pathlib import Path

ENDS = {"completed", "failed", "cancelled"}
LONG_MS = 5000
QUERY = """SELECT jsonb_build_object('scope',scope,'event',event,'scheduled_for',checkpoint->'scheduled_for')
 FROM runtime_history WHERE cursor>{after} ORDER BY scope,cursor"""


def container(name, dbname="postgres"):
    """Runs one read-only statement in the database container, as the cluster suites do."""
    def run(text):
        command = ["docker", "exec", "-i", "-e", "PGOPTIONS=-c default_transaction_read_only=on", name,
                   "psql", "-X", "-U", "postgres", "-d", dbname, "-Atq", "-v", "ON_ERROR_STOP=1"]
        done = subprocess.run(command, input=text, text=True, capture_output=True)
        if done.returncode:
            raise ValueError(f"读取失败：{done.stderr.strip()}")
        return done.stdout
    return run


def collect(sql, after=0):
    """The events after a cursor. `sql` runs a statement and returns its lines, such as `pool.sql`."""
    return [json.loads(line) for line in sql(QUERY.format(after=int(after))).splitlines() if line]


def quantiles(values):
    """Nearest rank, as in the performance reports."""
    if not values:
        return {"n": 0}
    ordered = sorted(values)
    return {"n": len(ordered), **{f"p{p}": ordered[math.ceil(p * len(ordered) / 100) - 1] for p in (50, 95, 99)},
            "max": ordered[-1]}


def requests(rows):
    """Request -> its events in order, and how many were accepted before the window."""
    if not rows:
        raise ValueError("这个时间窗里没有事件")
    grouped = defaultdict(list)
    for row in rows:
        grouped[row["scope"], row["event"]["request_id"]].append(row)
    whole = {key: sorted(events, key=lambda row: row["event"]["revision"]) for key, events in grouped.items()}
    earlier = [key for key, events in whole.items() if events[0]["event"]["revision"] != 1]
    for key in earlier:
        del whole[key]
    broken = [key[1] for key, events in whole.items()
              if [row["event"]["revision"] for row in events] != list(range(1, len(events) + 1))]
    if broken:
        raise ValueError(f"请求的事件不连续：{'、'.join(broken)}")
    unfinished = [key[1] for key, events in whole.items() if not any(row["event"]["status"] in ENDS for row in events)]
    if unfinished:
        named = "、".join(unfinished[:10]) + (" 等" if len(unfinished) > 10 else "")
        raise ValueError(f"{len(unfinished)} 个请求没有完成事件：{named}")
    return whole, len(earlier)


def waits(events):
    """(ready, started) of every time the request queued for a Runtime, the first since its acceptance."""
    ready = None
    for row in events:
        event = row["event"]
        if event["status"] == "queued" and ready is None:
            # Asked to wake later: it is not waiting before that. A deferral after a failed claim is.
            ready = max(event["time_ms"], row.get("scheduled_for") or 0)
        elif event["type"] == "request.started" and ready is not None:
            yield ready, event["time_ms"]
            ready = None
        elif event["status"] != "queued":
            ready = None


def commits(events):
    """Milliseconds between the commits of two steps in one run: the step counter moved both times."""
    counter, last = None, None
    for event in (row["event"] for row in events):
        if event["type"] == "request.started":
            counter, last = event["step"], None
        elif event["step"] != counter:
            if last is not None:
                yield event["time_ms"] - last
            counter, last = event["step"], event["time_ms"]
        if event["status"] != "running":
            last = None


def runs(events):
    """When a Runtime held the request."""
    since = None
    for event in (row["event"] for row in events):
        if event["status"] == "running" and since is None:
            since = event["time_ms"]
        elif event["status"] != "running" and since is not None:
            yield since, event["time_ms"]
            since = None


def free_spans(busy, slots):
    """When fewer than `slots` requests were running, before, between and after all of them."""
    count, since = 0, 0
    for at, change in sorted([(a, 1) for a, _ in busy] + [(b, -1) for _, b in busy]):
        if count < slots <= count + change:
            yield since, at
        elif count + change < slots <= count:
            since = at
        count += change
    yield since, math.inf


def idle_waits(whole, slots):
    """The requests that waited longer than LONG_MS although a place was free for that long."""
    free = [span for span in free_spans([span for events in whole.values() for span in runs(events)], slots) if span[1] > span[0]]
    ends = [end for _, end in free]
    found = []
    for (_, request), events in whole.items():
        for ready, started in waits(events):
            unused = 0
            for since, until in free[bisect.bisect_right(ends, ready):]:
                if since >= started:
                    break
                unused += min(until, started) - max(since, ready)
            if unused > LONG_MS:
                found.append({"request": request, "from": ready, "waited_ms": started - ready, "free_ms": unused})
    return found


def measure(rows, slots=None):
    """Quantiles in milliseconds. `slots`: how many requests all Runtimes together may run."""
    whole, earlier = requests(rows)
    first, between, steps, done = [], [], [], []
    for events in whole.values():
        queued = list(waits(events))
        first += [started - ready for ready, started in queued[:1]]
        between += [started - ready for ready, started in queued[1:]]
        steps += commits(events)
        end = next(row["event"] for row in events if row["event"]["status"] in ENDS)
        if end["status"] == "completed":
            done.append(end["time_ms"] - events[0]["event"]["time_ms"])
    ends = Counter(next(row["event"]["status"] for row in events if row["event"]["status"] in ENDS) for events in whole.values())
    result = {"requests": dict(ends), "accepted_before_window": earlier, "accepted_to_started": quantiles(first),
              "between_steps": quantiles(between), "commit_to_commit": quantiles(steps), "completion": quantiles(done)}
    return result | ({"idle_waits": idle_waits(whole, slots)} if slots else {})


def report(found):
    print("请求：" + "，".join(f"{status} {count}" for status, count in found["requests"].items())
          + f"；另有 {found['accepted_before_window']} 个在时间窗之前受理，没有计入")
    for key, label in (("accepted_to_started", "受理到开始"), ("between_steps", "步骤之间，排队到继续"),
                       ("commit_to_commit", "连续步骤的提交间隔，含执行"), ("completion", "受理到完成")):
        row = found[key]
        print(f"{label}：" + (f"{row['n']} 次，P50 {row['p50']} ms，P95 {row['p95']} ms，P99 {row['p99']} ms，最长 {row['max']} ms"
                              if row["n"] else "没有样本"))
    if "idle_waits" in found:
        print(f"有空闲执行位却等待超过 {LONG_MS // 1000} 秒：{len(found['idle_waits'])} 次")
        for row in found["idle_waits"]:
            print(f"  {row['request']} 等了 {row['waited_ms']} ms，其中 {row['free_ms']} ms 有空闲执行位")


def main(values=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    source = parser.add_mutually_exclusive_group(required=True)
    source.add_argument("--container", help="运行 PostgreSQL 的容器，只读查询")
    source.add_argument("--events", type=Path, help="用 --save 存下的事件")
    parser.add_argument("--dbname", default="postgres")
    parser.add_argument("--after", type=int, default=0, metavar="CURSOR", help="只看这个游标之后的事件")
    parser.add_argument("--slots", type=int, help="全部 Runtime 的并发位总数，给出后查有空位却久等的请求")
    parser.add_argument("--save", type=Path, help="把读到的事件存下来，供以后重算")
    parser.add_argument("--json", action="store_true")
    options = parser.parse_args(values)
    try:
        if options.events:
            rows = [json.loads(line) for line in options.events.read_text().splitlines() if line]
        else:
            rows = collect(container(options.container, options.dbname), options.after)
        if options.save:
            options.save.write_text("".join(json.dumps(row, ensure_ascii=False) + "\n" for row in rows))
        found = measure(rows, options.slots)
    except (OSError, ValueError) as error:
        raise SystemExit(f"cluster_latency: {error}") from error
    if options.json:
        print(json.dumps(found, ensure_ascii=False, indent=2))
    else:
        report(found)
    return 0


if __name__ == "__main__":
    sys.exit(main())
