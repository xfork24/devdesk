#!/usr/bin/env python3
"""Run `cargo test` to the end and name each failed test in a GitHub annotation.

A job log needs a login; annotations are readable by everyone who can read the repository.
Usage: python3 scripts/check/cargo-test.py [cargo test arguments]"""
import os
import re
import subprocess
import sys

ANNOTATIONS = 10  # GitHub shows ten errors of one step.
LENGTH = 3000
HEADER = re.compile(r"^---- (.+?) (?:stdout|stderr) ----$")
FAILED = re.compile(r"^test (.+?) \.\.\. FAILED$")


def failures(lines):
    """Each failed test with the output libtest printed for it, in order."""
    found, current = {}, None
    for line in lines:
        if header := HEADER.match(line):
            current = found.setdefault(header[1], [])
        elif line == "failures:" or line.startswith("test result:"):
            current = None
        elif current is not None:
            current.append(line)
        elif failed := FAILED.match(line):
            found.setdefault(failed[1], [])
    return {name: "\n".join(said).strip() for name, said in found.items()}


def annotation(name, said):
    text = f"{name}\n{said[:LENGTH]}".strip()
    for plain, escaped in (("%", "%25"), ("\r", "%0D"), ("\n", "%0A")):
        text = text.replace(plain, escaped)
    return f"::error title=cargo test::{text}"


def main(arguments):
    command = ["cargo", "test", "--no-fail-fast", *arguments]
    lines = []
    with subprocess.Popen(command, stdout=subprocess.PIPE, text=True, errors="replace") as process:
        for line in process.stdout:
            print(line, end="", flush=True)
            lines.append(line.rstrip("\n"))
    if process.returncode and os.environ.get("GITHUB_ACTIONS") == "true":
        for name, said in list(failures(lines).items())[:ANNOTATIONS]:
            print(annotation(name, said), flush=True)
    return process.returncode


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
