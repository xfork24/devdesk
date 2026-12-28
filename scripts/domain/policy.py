"""Reads and changes the rules of a running deployment: numbers, tokens, publisher keys, approvers."""

import argparse
import hashlib
import json
import os
import runpy
import secrets
import urllib.error
import uuid
from pathlib import Path

ops = runpy.run_path(str(Path(__file__).with_name("ops.py")))


def value(text):
    """`field=JSON`"""
    name, given = text.split("=", 1)
    return name, json.loads(given)


def digest(path):
    return hashlib.sha256(path.read_text().strip().encode()).hexdigest()


def issue(path, repeated):
    """A new token in a file of its own. Only its digest leaves this machine."""
    if repeated and path.exists():
        return digest(path)
    handle = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    with os.fdopen(handle, "w") as out:
        out.write(secrets.token_hex(32))
    return digest(path)


def decision(args):
    if args.action == "set":
        return {"change": {"set": dict(args.fields)}}
    if args.action == "issue":
        person = {"principal": args.principal, "role": args.role}
        if args.expires_at:
            person["expires_at"] = args.expires_at
        added = dict(person, digest=issue(args.token_file, args.command))
        return {"change": {"credentials": {"add": [added]}}}
    if args.action == "withdraw-token":
        gone = args.digest or digest(args.token_file)
        return {"change": {"credentials": {"withdraw": [gone]}}}
    if args.action == "trust":
        key = json.loads(args.key_file.read_text())
        return {"change": {"publisher_keys": {"add": [key]}}}
    if args.action == "distrust":
        return {"change": {"publisher_keys": {"withdraw": [args.key_id]}}}
    if args.action == "approvers":
        return {"change": {"release_approvers": json.loads(args.file.read_text())}}
    return {args.action: args.proposal}


def options():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("config", type=Path, help="the 0600 profile of ops.py")
    actions = parser.add_subparsers(dest="action", required=True)
    actions.add_parser("show", help="what is in force, open proposals and history")

    def change(name, text):
        found = actions.add_parser(name, help=text)
        found.add_argument("--reason", required=True)
        found.add_argument("--revision", type=int, required=True, help="as shown")
        found.add_argument("--command", help="repeat with the same one after no answer")
        return found

    change("set", "numbers and limits").add_argument(
        "fields", nargs="+", type=value, metavar="FIELD=JSON"
    )
    new = change("issue", "a new token, written to a new file")
    new.add_argument("--principal", required=True)
    new.add_argument("--role", required=True)
    new.add_argument("--expires-at", type=int, help="milliseconds")
    new.add_argument("--token-file", type=Path, required=True)
    gone = change("withdraw-token", "stops a token at once")
    which = gone.add_mutually_exclusive_group(required=True)
    which.add_argument("--digest")
    which.add_argument("--token-file", type=Path)
    change("trust", "a new publisher key").add_argument("key_file", type=Path)
    change("distrust", "stops the packages of a key").add_argument("key_id")
    change("approvers", "who decides on releases").add_argument("file", type=Path)
    change("confirm", "another administrator agrees").add_argument("proposal")
    change("withdraw", "gives up a proposal").add_argument("proposal")
    return parser


def main():
    args = options().parse_args()
    call = ops["connect"](args.config)[1]
    if args.action == "show":
        return print(json.dumps(call("policy"), indent=2, ensure_ascii=False))
    command = args.command or uuid.uuid4().hex
    try:
        receipt = call(
            "policy.update",
            command_id=command,
            expected_revision=args.revision,
            reason=args.reason,
            **decision(args),
        )
    except urllib.error.HTTPError as error:
        raise SystemExit(f"refused: {error.read().decode()} (command {command})")
    print(json.dumps(receipt, indent=2, ensure_ascii=False))


if __name__ == "__main__":
    main()
