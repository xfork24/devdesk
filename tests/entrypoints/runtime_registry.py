"""The release registry: nodes that vanish, two Controls that publish at once, and what it costs."""

import contextlib
import hashlib
import json
import signal
import time
import uuid
from concurrent.futures import ThreadPoolExecutor

from domain_runtime import until
from runtime_idle import count
from runtime_pool import crash, post, stop
from runtime_release import _sign
from runtime_scenes import main, scene

SIZE = """SELECT coalesce(max(length(body::text)),0) FROM runtime_record
    WHERE kind='meta' AND key='release'"""
OPEN = """SELECT count(*) FROM runtime_record WHERE kind='request'
    AND body->>'status' NOT IN ('completed','failed','cancelled')"""
AUDIT = """SELECT coalesce(json_agg(body ORDER BY (body->>'at')::bigint),'[]')
    FROM runtime_record WHERE kind='audit' AND body->>'kind'='release' AND body->>'action'='remove_node'"""


class Releases:
    """What the release administrator of one deployment does."""

    def __init__(self, pool):
        self.pool = pool

    def manage(self, op, url=None, **params):
        token = self.pool.tokens["admin"]
        return post(url or self.pool.url, token, "/release", dict(op=op, **params))

    def refused(self, reason, op, **params):
        try:
            answer = self.manage(op, **params)
        except AssertionError as error:
            assert reason in str(error), error
        else:
            raise AssertionError(f"expected refusal: {reason}, got {answer}")

    def manifest(self, name, protocol=1, **extra):
        return dict(
            self.pool.scope,
            environment=self.pool.cfg["namespace"],
            organization=self.pool.cfg["tenant"],
            protocol=protocol,
            package_digest=self.pool.cfg["digest"],
            bindings={"workflow": hashlib.sha256(name.encode()).hexdigest()},
        ) | extra

    def stage(self, *args, **extra):
        manifest = self.manifest(*args, **extra)
        return self.manage("stage", manifest=manifest)["release_id"]

    def ready(self, release, nodes=1, seconds=60):
        def poll():
            found = self.manage("status")["ready"][release]
            return found if len(found) >= nodes else None

        return until(poll, seconds)

    def promote(self, release, **params):
        revision = self.manage("status")["revision"]
        params = {"approval": f"approve-{revision}", **params}
        return self.manage(
            "promote", release_id=release, expected_revision=revision, **params
        )

    def first(self, name="baseline", nodes=1):
        release = self.stage(name)
        self.ready(release, nodes)
        self.promote(release)
        return release


@contextlib.contextmanager
def managed(args, **settings):
    """A deployment whose releases are managed, with a signed package."""
    with scene(args, managed_release=True, protocol=1, **settings) as pool:
        _sign(pool)
        yield pool, Releases(pool)


def constant(args):
    """The registry is as large after many requests as after a few."""
    with managed(args, parallel_requests=4) as (pool, releases):
        # Both Controls give the facts their places in the feed.
        pool.start("control")
        pool.start("control")
        pool.start("runtime")
        releases.first()
        sizes, done = [], 0
        for total in (5, 50, 150):
            with ThreadPoolExecutor(8) as callers:
                list(callers.map(lambda _: pool.submit("plain"), range(total - done)))
            done = total
            until(lambda: pool.sql(OPEN) == "0", 120)
            sizes.append(int(pool.sql(SIZE)))
        print(f"registry of {sizes} bytes after 5, 50 and 150 requests", flush=True)
        # Everything that ended is counted once, in one unbroken chain.
        page, seen = {}, []
        while True:
            page = releases.manage("evidence", **page)
            seen += page["items"]
            if not page["items"]:
                break
            page = {
                "after": page["next_cursor"],
                "source": page["source"],
                "previous": page["items"][-1]["chain"],
            }
        assert len(seen) == len({item["id"] for item in seen}) == done, len(seen)
        assert releases.manage("status")["evidence_cursor"] == done
        assert max(sizes) - min(sizes) < 64, sizes


def lost_node(args):
    """AH-12: a node that will never come back is removed, and the protocol can be raised."""
    with managed(args) as (pool, releases):
        pool.start("control")
        dead = pool.start("runtime")
        asleep = pool.start("runtime")
        old = releases.first(nodes=2)
        nodes = set(releases.manage("status")["ready"][old])
        rid = pool.submit("slow 3000")
        until(lambda: pool.row(rid)["status"] == "running")
        holder = pool.row(rid)["node"]
        crash(dead)
        # This one only looks dead: it stops in the middle of what it does.
        asleep.send_signal(signal.SIGSTOP)
        pool.callback(asleep.send_signal, signal.SIGCONT)
        pool.cfg["protocol"] = 2
        pool.start("runtime")
        new = releases.stage("revision", 2)
        survivor = releases.ready(new)[0]
        # Its lease decides who goes on, whatever the registry says about the node.
        assert pool.settled(rid)["status"] == "completed"
        assert pool.row(rid)["node"] == survivor
        releases.promote(new)
        raise_minimum = dict(protocol=2, approval="upgrade", expected_revision=2)
        releases.refused("node_not_upgraded", "raise_minimum", **raise_minimum)
        releases.refused(
            "node_alive", "remove_node", node=survivor, expected_revision=2
        )

        def silent():
            status = releases.manage("status")
            return not nodes & set(status["ready"][old])

        until(silent, 60)
        releases.refused("node_not_upgraded", "raise_minimum", **raise_minimum)
        for node in nodes:
            releases.manage("remove_node", node=node, expected_revision=2)
        releases.refused(
            "unknown_node", "remove_node", node=holder, expected_revision=2
        )
        audit = json.loads(pool.sql(AUDIT))
        assert {row["detail"]["command"]["node"] for row in audit} == nodes
        assert {row["actor"] for row in audit} == {"admin"}
        assert releases.manage("raise_minimum", **raise_minimum)["minimum_protocol"] == 2
        # The sleeper wakes up. It registers again, and has no right from before.
        asleep.send_signal(signal.SIGCONT)
        returned = until(lambda: nodes & set(releases.manage("status")["nodes"]), 60)
        status = releases.manage("status")
        for node in returned:
            assert not status["nodes"][node]["packages"], status["nodes"][node]
        for n in range(4):
            made = pool.submit(f"plain {n}")
            assert pool.settled(made)["status"] == "completed"
            assert pool.row(made)["node"] == survivor
        revisions = [e["revision"] for e in pool.timeline(rid)]
        assert revisions == list(range(1, len(revisions) + 1)), revisions


def publish_race(args):
    """AC-11: two Controls publish different releases at the same revision. One of them wins."""
    with managed(args) as (pool, releases):
        pool.start("control")
        first = pool.url
        pool.start("control")
        second = pool.url
        pool.start("runtime")
        releases.first()
        names = [releases.stage("left"), releases.stage("right")]
        for name in names:
            releases.ready(name)
        for n in range(12):
            revision = releases.manage("status")["revision"]

            def publish(side):
                url, target = side
                try:
                    return releases.manage(
                        "promote",
                        url=url,
                        release_id=target,
                        approval=f"race-{n}-{target[:8]}",
                        expected_revision=revision,
                    )
                except AssertionError as error:
                    return str(error)

            with ThreadPoolExecutor(3) as both:
                accepted = both.submit(pool.submit, f"plain {n}")
                answers = list(both.map(publish, zip((first, second), names)))
            won = [a for a in answers if isinstance(a, dict)]
            lost = [a for a in answers if isinstance(a, str)]
            assert len(won) == 1 and "release_revision_changed" in lost[0], answers
            status = releases.manage("status")
            assert status["revision"] == revision + 1
            assert status["active"] == won[0]["release_id"]
            assert pool.settled(accepted.result())["status"] == "completed"
        decisions = releases.manage("status")["decisions"].values()
        assert len(decisions) == len({d["revision"] for d in decisions}) == 13


def idle(args):
    """Managed releases cost nothing while nobody works."""
    with managed(args) as (pool, releases):
        pool.start("control")
        pool.start("control")
        pool.start("runtime")
        pool.start("runtime")
        releases.first(nodes=2)
        rid = pool.submit("plain")
        assert pool.settled(rid)["status"] == "completed"
        pool.archive(rid)
        time.sleep(3)
        count(pool.sql, " with managed releases", 6)


def orderly(args):
    """A node that is stopped in order leaves by itself and blocks nothing."""
    with managed(args) as (pool, releases):
        pool.start("control")
        old = pool.start("runtime")
        releases.first()
        pool.cfg["protocol"] = 2
        pool.start("runtime")
        new = releases.stage("revision", 2)
        releases.ready(new)
        releases.promote(new)
        stop(old)
        command = dict(protocol=2, approval=uuid.uuid4().hex, expected_revision=2)
        assert releases.manage("raise_minimum", **command)["minimum_protocol"] == 2


def withdrawn(args):
    """A release that was staged by mistake is taken back, and can be staged again."""
    with managed(args) as (pool, releases):
        pool.start("control")
        pool.start("runtime")
        old = releases.first()
        failed = pool.submit("fail")
        assert pool.settled(failed)["status"] == "failed"

        def evidence():
            items = releases.manage("evidence")["items"]
            return next((i["id"] for i in items if i["kind"] != "completed"), None)

        receipts = {
            name: hashlib.sha256(name.encode()).hexdigest()
            for name in ("build_receipt", "replay_receipt")
        }
        digest = pool.cfg["digest"]
        proof = {"channel": "workflow", "evidence_id": until(evidence, 60), **receipts}
        repair = {"bindings": {"workflow": digest}, "improvement": proof}
        releases.manage(
            "authorize_improvement",
            action="build",
            approval="build",
            source=releases.manage("status")["source"],
            baseline=old,
            manifest=releases.manifest("repair", **repair),
        )
        for name, extra in (("revision", {}), ("repair", repair)):
            new = releases.stage(name, **extra)
            releases.ready(new)
            before = releases.manage("status")
            answer = releases.manage("retire", release_id=new, expected_revision=1)
            assert answer["retired"] == new
            after = releases.manage("status")
            assert set(after["manifests"]) == set(after["ready"]) == {old}, after
            for part in ("active", "revision", "improvements", "decisions"):
                assert after[part] == before[part], part
            releases.refused("unknown_release", "retire", release_id=new, expected_revision=1)
            releases.refused(
                "unknown_release", "promote", release_id=new, expected_revision=1, approval="x"
            )
            assert releases.stage(name, **extra) == new
            releases.ready(new)
            again = releases.manage("status")
            assert again["manifests"] == before["manifests"]
            assert again["improvements"] == before["improvements"]
            if not extra:
                releases.manage("retire", release_id=new, expected_revision=1)
        assert new in again["improvements"]
        releases.promote(new)
        rid = pool.submit("plain")
        assert pool.settled(rid)["release_id"] == new


if __name__ == "__main__":
    main(
        __doc__,
        {
            "constant": constant,
            "lost_node": lost_node,
            "publish_race": publish_race,
            "idle": idle,
            "orderly": orderly,
            "withdrawn": withdrawn,
        },
    )
