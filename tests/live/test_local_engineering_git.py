"""Exercise the isolated trial's Git writes and local PR protocol, with no model credentials."""

import json
import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

from local_engineering_git import ACTOR, NODE, REPO, SAFE, URL, install


class BaselineRegistrationTest(unittest.TestCase):
    def test_newline_does_not_allow_edited_or_skipped_assertions(self):
        import sys
        from unittest.mock import patch

        trial = str(Path(__file__).resolve().parent / "domain_onboarding")
        with patch.object(sys, "path", [trial, *sys.path]):
            from engineering_evidence_run import verify_registration

        imports = 'import assert from "node:assert/strict";\n'
        assertion = 'assert.equal(actual, expected);\n'
        original = imports + assertion
        head = 'import test from "node:test";\n' + imports
        start = 'test("generated", () => {\n'
        for end in ["});\n", "\n});"]:
            candidate = head + start + assertion + end
            verify_registration(original, candidate)
            for changed in [
                candidate.replace("expected", "actual"),
                candidate.replace("test(", "test.skip("),
                candidate.replace(assertion, ""),
                head + assertion + start + end,
                candidate.replace("});", "\n});"),
            ]:
                with self.assertRaises(AssertionError):
                    verify_registration(original, changed)


class LocalEngineeringGitTest(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name).resolve()
        self.seed = self.root / "seed"
        self.seed.mkdir()
        (self.seed / "base").write_text("package")
        daemon = install(self.root, self.seed)
        self.addCleanup(daemon.wait, 5)
        self.addCleanup(daemon.terminate)
        self.env = {
            **os.environ,
            **SAFE,
            "PATH": str(self.root / "bin") + os.pathsep + os.environ["PATH"],
        }
        self.git("remote", "add", "origin", URL)

    def git(self, *args):
        return subprocess.check_output(
            [
                "git",
                "-c",
                "user.email=test@localhost",
                "-c",
                "user.name=Synthetic",
                *args,
            ],
            cwd=self.seed,
            env=self.env,
            text=True,
            stderr=subprocess.PIPE,
        ).strip()

    def gh(self, path, payload=None):
        args = ["gh", "api", "--hostname", "github.com"]
        if payload:
            args.extend(["--method", "POST"])
        args.append(path)
        if payload:
            args.extend(["--input", "-"])
        return json.loads(
            subprocess.check_output(
                args,
                input=json.dumps(payload),
                text=True,
                env=self.env,
                stderr=subprocess.PIPE,
            )
        )

    def test_private_rebase_reads_only_this_projects_frozen_commits(self):
        projects = self.root / "host/data/software-development/projects"
        project = projects / "ee652d65-b190-4962-8f78-261a8a811665"
        session = project / "execution/sessions/42478924-d894-418a-bd83-a81a6ed776be"
        scratch = session / "state/runtime/delivery-rebase/.tmpTrial"
        scratch.mkdir(parents=True)
        repo = project / "repository"
        self.git("init", "--bare", str(scratch))
        sha = self.git("rev-parse", "HEAD")
        shutil.copytree(self.seed, repo)

        def fetch(source, target="target"):
            self.git(
                "-C",
                str(scratch),
                "-c",
                "protocol.file.allow=always",
                "fetch",
                "--no-tags",
                "--no-recurse-submodules",
                "--no-write-fetch-head",
                str(source),
                sha + ":refs/heads/source",
                sha + ":refs/heads/" + target,
            )

        with self.assertRaises(subprocess.CalledProcessError):
            fetch(self.seed)
        with self.assertRaises(subprocess.CalledProcessError):
            fetch(repo, "other")
        fetch(repo)
        self.assertEqual(self.git("-C", str(scratch), "rev-parse", "target"), sha)
        self.assertEqual(self.git("-C", str(scratch), "rev-parse", "source"), sha)

    def test_local_git_merge_bound_to_current_pr(self):
        self.assertEqual(self.gh("user"), ACTOR)
        api = "repos/" + REPO + "/"
        initial = self.git("rev-parse", "main")
        pulls = []
        for name in ("quantity", "labour"):
            self.git("checkout", "-b", name, "main")
            (self.seed / name).write_text(name)
            self.git("add", name)
            self.git("commit", "-m", name)
            self.git("push", "origin", name)
            row = self.gh(
                api + "pulls",
                {"head": name, "base": "main", "body": name, "title": name},
            )
            self.assertTrue(row["mergeable"])
            self.assertEqual(row["base"]["sha"], initial)
            pulls.append(row)
        previous = initial
        for pull in pulls:
            row = self.gh(api + "pulls/" + str(pull["number"]))
            self.assertEqual(row["base"]["sha"], previous)
            sha = row["merge_commit_sha"]
            status = self.gh(
                api + "statuses/" + sha, {"state": "success", "context": "trial"}
            )
            self.assertEqual(
                self.gh(api + "commits/" + sha + "/statuses?per_page=100"), [status]
            )
            operation = {
                "repositoryId": NODE,
                "clientMutationId": "trial",
                "refUpdates": [
                    {
                        "name": "refs/heads/main",
                        "beforeOid": previous,
                        "afterOid": sha,
                        "force": False,
                    }
                ],
            }
            self.gh("graphql", {"variables": {"input": operation}})
            self.assertTrue(self.gh(api + "pulls/" + str(row["number"]))["merged"])
            self.assertEqual(
                self.git("ls-remote", "origin", "refs/heads/main").split()[0], sha
            )
            with self.assertRaises(subprocess.CalledProcessError):
                self.gh("graphql", {"variables": {"input": operation}})
            previous = sha
        self.git("fetch", "origin", "main")
        self.assertEqual(
            self.git("ls-tree", "--name-only", "origin/main").split(),
            ["base", "labour", "quantity"],
        )

    def test_rejects_foreign_urls_and_repositories(self):
        with self.assertRaises(subprocess.CalledProcessError):
            self.git("ls-remote", "https://example.invalid/not-this-repo.git")
        with self.assertRaises(subprocess.CalledProcessError):
            self.gh("repos/elsewhere/unrelated/branches/main")
