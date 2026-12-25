"""Operator side of the single-instance assistant pilot. Never run inside a candidate checkout."""

import hashlib
import json
import os
import re
import subprocess
import tempfile
import time


def require(ok, message):
    if not ok:
        raise ValueError(message)


def sha(data):
    return hashlib.sha256(data).hexdigest()


def git(repo, *args):
    return subprocess.check_output(["git", "-C", repo, *args], text=True)


def atomic(path, value):
    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as f:
        f.write(
            json.dumps(
                value, ensure_ascii=False, sort_keys=True, separators=(",", ":")
            ).encode()
        )
        f.flush()
        os.fsync(f.fileno())
    os.replace(f.name, path)
    fd = os.open(path.parent, os.O_RDONLY)
    try:
        os.fsync(fd)
    finally:
        os.close(fd)


def valid_path(name):
    require(
        re.fullmatch(r"(?:crates/host/src|extensions)/[A-Za-z0-9_./-]+", name)
        and not any(part.startswith(".") for part in name.split("/")),
        "Out of scope path",
    )


def authorize(queue, repo, project, operator, recipe, sources, *, package_digest=None):
    """Export only reviewed excerpts, never a working directory or executable command."""
    require(recipe in ("host", "extension") and operator and project, "Missing scope")
    queue.mkdir(mode=0o700, parents=True, exist_ok=True)
    require(not queue.stat().st_mode & 0o077, "Private pilot queue required")
    base = git(repo, "rev-parse", "HEAD").strip()
    for name, excerpt in sources.items():
        valid_path(name)
        require(
            excerpt
            and len(excerpt) <= 32768
            and git(repo, "show", base + ":" + name).count(excerpt) == 1,
            "Stale excerpt",
        )
    atomic(
        queue / "grant.json",
        dict(
            base=base,
            project=project,
            operator=operator,
            recipe=recipe,
            sources=sources,
            **(
                {
                    "drafts": {
                        "type_ref": "software-development.feature:1",
                        "digest": package_digest,
                        "title": "软件开发项目 Feature 立项与依赖登记",
                    }
                }
                if package_digest
                else {}
            ),
            expires=int(time.time() * 1000) + 1800000,
        ),
    )


class Request:
    def __init__(self, queue, operation):
        require(re.fullmatch("[a-f0-9]{64}", operation), "Bad operation")
        self.queue = queue
        self.id = operation
        self.request = queue / (operation + ".request")
        self.status = queue / (operation + ".status")

    def report(self, status, **evidence):
        atomic(self.status, dict(id=self.id, status=status, **evidence))

    def claim(self, repo, checkout, approved_digest):
        if self.status.exists():
            return json.loads(self.status.read_text())
        marker = self.queue / (self.id + ".claim")
        if marker.exists():
            # The exclusive claim survived but the status write did not. Never
            # make a second checkout or overwrite another supervisor's status.
            return {"id": self.id, "status": "needs_reconciliation", "phase": "claim"}
        body = self.request.read_bytes()
        require(
            sha(body) == approved_digest,
            "Independent approval must match the entire request",
        )
        data = json.loads(body)
        raw = (self.queue / "grant.json").read_bytes()
        grant = json.loads(raw)
        require(
            data["grant"] == sha(raw)
            and data["id"] == self.id
            and all(
                data[k] == grant[k] for k in ("base", "recipe", "project", "operator")
            )
            and grant["expires"] > time.time() * 1000,
            "Stale grant",
        )
        change = data["change"]
        name = change["path"]
        valid_path(name)
        before, after = change["before"], change["after"]
        require(
            before and before != after and grant["sources"][name].count(before) == 1,
            "Bad edit",
        )
        base = grant["base"]
        require(git(repo, "rev-parse", "HEAD").strip() == base, "Base changed")
        require(
            git(repo, "ls-tree", base, "--", name).startswith(("100644 ", "100755 ")),
            "Not a regular file",
        )
        original = git(repo, "show", base + ":" + name)
        require(original.count(before) == 1, "Ambiguous edit")
        # A disconnected caller can only inspect the existing claim.
        with marker.open("x") as f:
            f.write(approved_digest)
            f.flush()
            os.fsync(f.fileno())
        self.report("claimed", base=base, digest=approved_digest)
        git(repo, "worktree", "add", "--detach", str(checkout), base)
        source = checkout / name
        require(
            source.resolve().is_relative_to(checkout.resolve())
            and source.read_text() == original,
            "Source changed",
        )
        source.write_text(original.replace(before, after, 1))
        git(checkout, "diff", "--check")
        git(
            checkout,
            "-c",
            "user.name=DevDesk Assistant",
            "-c",
            "user.email=assistant@localhost",
            "commit",
            "-m",
            "Implement reviewed pilot request " + self.id,
            "--",
            name,
        )
        commit = git(checkout, "rev-parse", "HEAD").strip()
        self.report("implemented", base=base, commit=commit, digest=approved_digest)
        return json.loads(self.status.read_text())

    def adopt(self, commit, artifact, verify, instance, promote, probe, restore):
        """Run under the independent supervisor. The pilot owns both listeners.
        verify checks the publisher proof before a durable, exclusive handoff.
        promote must return only once the previous writer has drained.
        """
        current = json.loads(self.status.read_text())
        if current["status"] != "implemented":
            return current
        marker = self.queue / (self.id + ".handoff")
        if marker.exists():
            return {"id": self.id, "status": "needs_reconciliation", "phase": "handoff"}
        raw = self.request.read_bytes()
        request = json.loads(raw)
        require(
            sha(raw) == current["digest"] and commit == current["commit"],
            "Candidate drift",
        )
        grant = (self.queue / "grant.json").read_bytes()
        require(
            sha(grant) == request["grant"]
            and json.loads(grant)["expires"] > time.time() * 1000,
            "Expired authority",
        )
        digest = sha(artifact.read_bytes())
        verify(artifact, commit)
        require(sha(artifact.read_bytes()) == digest, "Artifact changed")
        require(
            (self.queue / "grant.json").read_bytes() == grant
            and json.loads(grant)["expires"] > time.time() * 1000,
            "Revoked authority",
        )
        handoff = {
            "commit": commit,
            "artifact": digest,
            "instance": instance,
        }
        with marker.open("x") as f:
            json.dump(handoff, f)
            f.flush()
            os.fsync(f.fileno())
        self.report("adopting", **handoff)
        try:
            promote(instance, artifact)
            successor = probe()
            require(
                bool(successor)
                and (successor != instance) == (request["recipe"] == "host"),
                "Wrong live instance",
            )
        except Exception as failure:  # noqa: BLE001 - all driver failures require reconciliation
            self.report("restoring", reason=type(failure).__name__, **handoff)
            try:
                restored = restore()
                require(restored, "Baseline failed verification")
                self.report("rolled_back", restored=restored, **handoff)
            except Exception:
                self.report("needs_reconciliation", **handoff)
                raise
        else:
            self.report("verified", successor=successor, **handoff)
        return json.loads(self.status.read_text())


def drain(post, process, instance, timeout=180):
    """Never kill a writer. A lost reply is reconciled by the supervisor."""
    post("/drain", {"instance_id": instance})
    try:
        require(process.wait(timeout=timeout) == 0, "Unclean shutdown")
    except subprocess.TimeoutExpired:
        post("/drain", {"instance_id": instance, "cancel": True})
        raise
