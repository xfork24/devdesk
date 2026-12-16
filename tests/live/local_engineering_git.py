"""Loopback-only Git transport and a local PR ledger for isolated software trials.

The test Host uses the production Git and PR adapters. Only its own process
receives these two CLI entry points. Real Git writes are scoped to a temporary
bare repository. The local actor and API are synthetic, never GitHub evidence.
"""

import fcntl
import json
import os
import re
import shutil
import socket
import subprocess
import sys
import time
from pathlib import Path
from urllib.parse import parse_qs, unquote, urlsplit

REPO = "devdesk-local/onboarding-trial"
URL = "https://github.com/" + REPO + ".git"
ACTOR = {"id": 41001, "login": "devdesk-synthetic"}
NODE = "devdesk-local-trial"
SAFE = {
    "GIT_CONFIG_NOSYSTEM": "1",
    "GIT_CONFIG_GLOBAL": "/dev/null",
    "GIT_TERMINAL_PROMPT": "0",
    "GIT_ALLOW_PROTOCOL": "git",
}


def _test_environment():
    # Git subprocesses never need the operator's ambient repository, credentials,
    # hooks, or model settings. The worker receives the model only via the Host.
    return {
        **{
            k: v
            for k, v in os.environ.items()
            if k in ("PATH", "HOME", "USER", "TMPDIR", "LANG")
        },
        **SAFE,
    }


def install(root, seed):
    """Start a private loopback Git daemon and restrict this Host to its sole URL."""
    bindir = root / "bin"
    bindir.mkdir(mode=0o700, exist_ok=True)
    public = root / "loopback"
    public.mkdir(mode=0o700, exist_ok=True)
    binary = shutil.which("git")
    assert binary and os.path.isabs(binary)
    local = public / "trial.git"
    if not local.exists():
        call = [
            binary,
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "user.name=Local trial",
            "-c",
            "user.email=synthetic@localhost",
            "-c",
            "commit.gpgSign=false",
        ]
        for args in [
            ["init", "-b", "main"],
            ["add", "."],
            ["commit", "-m", "Synthetic SDK baseline"],
        ]:
            subprocess.run(
                call + args,
                cwd=seed,
                env=_test_environment(),
                check=True,
                stdout=subprocess.DEVNULL,
            )
        subprocess.run(
            call + ["clone", "--bare", "--no-hardlinks", str(seed), str(local)],
            env={**_test_environment(), "GIT_ALLOW_PROTOCOL": "file"},
            check=True,
        )
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    daemon = subprocess.Popen(
        [
            binary,
            "daemon",
            "--reuseaddr",
            "--listen=127.0.0.1",
            "--port=" + str(port),
            "--enable=receive-pack",
            "--export-all",
            "--base-path=" + str(public),
            str(public),
        ],
        env=_test_environment(),
        cwd=public,
        start_new_session=True,
    )
    for _ in range(50):
        if daemon.poll() is not None:
            raise RuntimeError("Loopback Git daemon exited")
        result = subprocess.run(
            [
                binary,
                "ls-remote",
                "--exit-code",
                f"git://127.0.0.1:{port}/trial.git",
                "refs/heads/main",
            ],
            env=_test_environment(),
            check=False,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        if result.returncode == 0:
            break
        time.sleep(0.05)
    else:
        daemon.terminate()
        daemon.wait(timeout=5)
        raise RuntimeError("Loopback Git daemon not ready")
    settings = {"binary": binary, "local": str(local), "port": port, "root": str(root)}
    (bindir / "settings.json").write_text(json.dumps(settings))
    for name in ("gh", "git"):
        path = bindir / name
        path.write_text(
            f'#!{sys.executable}\nimport runpy\nrunpy.run_path({str(Path(__file__).resolve())!r})["cli"]()\n'
        )
        path.chmod(0o700)
    return daemon


def call_git(config, *args):
    return subprocess.check_output(
        [
            config["binary"],
            "--git-dir",
            config["local"],
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "user.name=Local trial",
            "-c",
            "user.email=synthetic@localhost",
            *args,
        ],
        text=True,
        env=_test_environment(),
        stderr=subprocess.DEVNULL,
    ).strip()


def serve(config, method, endpoint, args, body):
    """Serialize local pull creation and exact compare-and-swap under a journal lock."""
    root = Path(config["root"])
    path = root / "pulls.json"
    journal = (
        json.loads(path.read_text()) if path.exists() else {"pulls": [], "statuses": {}}
    )

    def save():
        temp = path.with_suffix(".tmp")
        temp.write_text(json.dumps(journal, indent=2))
        temp.replace(path)

    def git(*args):
        return call_git(config, *args)

    def ref(branch):
        full = "refs/heads/" + branch
        git("check-ref-format", full)
        try:
            return git("rev-parse", "--verify", full)
        except subprocess.CalledProcessError:
            return None

    def head(branch):
        result = ref(branch)
        if not result:
            raise ValueError("Unknown local branch")
        return result

    def commit(oid):
        if not re.fullmatch("[a-f0-9]{40}", oid):
            raise ValueError("Expected commit SHA")
        return {
            "sha": oid,
            "tree": {"sha": git("rev-parse", oid + "^{tree}")},
            "parents": [
                {"sha": v} for v in git("show", "-s", "--format=%P", oid).split()
            ],
        }

    def refresh(row):
        if row["merged"]:
            return row
        base, tip = head(row["base"]["ref"]), head(row["head"]["ref"])
        if base == row.get("merge_commit_sha"):
            row.update(state="closed", merged=True, merged_by=ACTOR)
        elif row["head"].get("sha") != tip or row["base"].get("sha") != base:
            row["base"]["sha"], row["head"]["sha"] = base, tip
            try:
                tree = git("merge-tree", "--write-tree", base, tip)
                revision = git(
                    "commit-tree",
                    tree,
                    "-p",
                    base,
                    "-p",
                    tip,
                    "-m",
                    "Trial merge #" + str(row["number"]),
                )
                git("update-ref", f"refs/pull/{row['number']}/merge", revision)
                row.update(
                    mergeable=True, mergeable_state="clean", merge_commit_sha=revision
                )
            except subprocess.CalledProcessError:
                row.update(
                    mergeable=False, mergeable_state="dirty", merge_commit_sha=None
                )
        save()
        return row

    if endpoint == "user":
        return ACTOR
    if endpoint == "graphql":
        if body:
            change = body["variables"]["input"]
            (mutation,) = change["refUpdates"]
            if (
                change["repositoryId"] != NODE
                or mutation["force"]
                or not mutation["name"].startswith("refs/heads/")
            ):
                raise ValueError("Invalid CAS")
            key = mutation["name"].removeprefix("refs/heads/")
            old, new = mutation["beforeOid"], mutation["afterOid"]
            if not any(
                row["base"]["ref"] == key
                and not row["merged"]
                and new in (row["merge_commit_sha"], row["head"]["sha"])
                and row["base"]["sha"] == old
                for row in journal["pulls"]
            ):
                raise ValueError("CAS is not bound to a local PR")
            git("merge-base", "--is-ancestor", old, new)
            git("update-ref", mutation["name"], new, old)
            for row in journal["pulls"]:
                if (
                    row["base"]["ref"] == key
                    and not row["merged"]
                    and new in (row["head"]["sha"], row["merge_commit_sha"])
                ):
                    row.update(
                        state="closed",
                        merged=True,
                        merged_by=ACTOR,
                        merge_commit_sha=new,
                    )
            save()
            return {
                "data": {"updateRefs": {"clientMutationId": change["clientMutationId"]}}
            }
        params = dict(arg.split("=", 1) for arg in args if "=" in arg)
        if params["owner"] + "/" + params["name"] != REPO:
            raise ValueError("Foreign repository")
        branch = (params.get("branch") or params["ref"]).removeprefix("refs/heads/")
        oid = ref(branch)
        page = {"hasNextPage": False}
        return {
            "data": {
                "repository": {
                    "id": NODE,
                    "nameWithOwner": REPO,
                    "viewerPermission": "WRITE",
                    "ref": {
                        "prefix": "refs/heads/",
                        "name": branch,
                        "target": {"oid": oid},
                    }
                    if oid
                    else None,
                    "branchProtectionRules": {"totalCount": 0, "pageInfo": page},
                    "rulesets": {"nodes": [], "pageInfo": page},
                }
            }
        }
    url = urlsplit(endpoint)
    base = "repos/" + REPO
    if url.path == base:
        return {"full_name": REPO, "node_id": NODE}
    if not url.path.startswith(base + "/"):
        raise ValueError("Unknown repository API")
    key = unquote(url.path[len(base) + 1 :])
    if key.startswith("branches/"):
        branch = key.removeprefix("branches/")
        return {"name": branch, "protected": False, "commit": {"sha": head(branch)}}
    if key.startswith("rules/branches/"):
        return []
    if key.startswith("git/commits/"):
        return commit(key.rsplit("/", 1)[1])
    if key == "pulls" and method == "POST":
        number = len(journal["pulls"]) + 1
        row = {
            "number": number,
            "state": "open",
            "draft": False,
            "body": body["body"],
            "user": ACTOR,
            "title": body["title"],
            "html_url": "http://127.0.0.1/local-trial/pull/" + str(number),
            "merged": False,
            "merged_by": None,
            **{
                f: {"repo": {"full_name": REPO}, "ref": body[f]}
                for f in ("head", "base")
            },
        }
        journal["pulls"].append(row)
        return refresh(row)
    if key == "pulls":
        q = parse_qs(url.query)
        return [
            refresh(row)
            for row in journal["pulls"]
            if row["head"]["ref"] == q["head"][0].split(":", 1)[-1]
            and row["base"]["ref"] == q["base"][0]
        ]
    if key.startswith("pulls/"):
        return refresh(journal["pulls"][int(key.split("/")[1]) - 1])
    if key.startswith("statuses/") and method == "POST":
        sha = key.split("/")[1]
        commit(sha)
        row = {**body, "creator": ACTOR, "sha": sha}
        journal["statuses"].setdefault(sha, []).insert(0, row)
        save()
        return row
    if key.startswith("commits/") and key.endswith("/statuses"):
        return journal["statuses"].get(key.split("/")[1], [])
    raise ValueError("Unknown local PR endpoint")


def _private_bundle_fetch(root, args):
    """Recognize CliGit's read of exactly two frozen commits for a scratch rebase."""
    if (
        len(args) < 11
        or args[-11] != "-C"
        or args[-9:-3]
        != [
            "-c",
            "protocol.file.allow=always",
            "fetch",
            "--no-tags",
            "--no-recurse-submodules",
            "--no-write-fetch-head",
        ]
    ):
        return False
    scratch, repo = Path(args[-10]), Path(args[-3])
    projects = root / "host/data/software-development/projects"
    project = repo.parent
    uid = "[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}"
    return (
        project.parent == projects
        and re.fullmatch(uid, project.name)
        and repo.name == "repository"
        and repo.resolve() == repo
        and scratch.resolve() == scratch
        and scratch.is_relative_to(project)
        and re.fullmatch(
            f"execution/sessions/{uid}/state/runtime/delivery-rebase/[.]tmp[A-Za-z0-9_-]+",
            str(scratch.relative_to(project)),
        )
        and all(
            re.fullmatch(f"[0-9a-f]{{40}}:refs/heads/{name}", ref)
            for ref, name in zip(args[-2:], ["source", "target"])
        )
    )


def cli():
    cfg = json.loads(Path(sys.argv[0]).with_name("settings.json").read_text())
    args = sys.argv[1:]
    if Path(sys.argv[0]).name == "git":
        if _private_bundle_fetch(Path(cfg["root"]), args):
            # Do not pass caller options or permit network transport in this mode.
            os.execve(
                cfg["binary"],
                [
                    cfg["binary"],
                    "-c",
                    "core.hooksPath=/dev/null",
                    "-c",
                    "core.fsmonitor=false",
                    *args[-11:],
                ],
                {**os.environ, **SAFE, "GIT_ALLOW_PROTOCOL": "file"},
            )
        # Keep origin intact for identity checks. Constrain all network commands
        # to git://127.0.0.1, no ambient auth, hooks, URL rewrites or fallbacks.
        network = any(a in {"push", "ls-remote", "fetch", "clone"} for a in args)
        extra = []
        if network:
            remote = f"git://127.0.0.1:{cfg['port']}/trial.git"
            if any(
                "://" in a
                and a
                not in [
                    URL,
                    "credential.https://github.com.helper=!gh auth git-credential",
                ]
                for a in args
            ):
                raise ValueError("Remote outside synthetic repository")
            extra = ["-c", f"url.{remote}.insteadOf={URL}"]
        os.execve(cfg["binary"], [cfg["binary"], *extra, *args], {**os.environ, **SAFE})
    if args[:3] != ["api", "--hostname", "github.com"]:
        raise ValueError("Only API calls are supported locally")
    args = args[3:]
    method = "GET"
    if args[0] == "--method":
        method, args = args[1], args[2:]
    endpoint = args[0]
    with (Path(cfg["root"]) / "api.log").open("a") as stream:
        fcntl.flock(stream, fcntl.LOCK_EX)
        print(method, endpoint, file=stream, flush=True)
        value = serve(
            cfg,
            method,
            endpoint,
            args[1:],
            json.load(sys.stdin) if "--input" in args else None,
        )
    print(value["login"] if "--jq" in args else json.dumps(value))
