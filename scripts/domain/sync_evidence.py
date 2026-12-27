"""Pull one authorized RSI feed. No write credentials, proposal or release access."""

import argparse
import fcntl
import json
import os
import stat
import subprocess
import tempfile
import time
from pathlib import Path
from urllib.parse import urlsplit
from urllib.request import HTTPRedirectHandler, Request, build_opener


class NoRedirect(HTTPRedirectHandler):
    def redirect_request(self, *args, **kwargs):
        return None


def read(path):
    with os.fdopen(os.open(path, os.O_RDONLY | os.O_NOFOLLOW)) as f:
        info = os.fstat(f.fileno())
        if (
            not stat.S_ISREG(info.st_mode)
            or info.st_mode & 0o077
            or info.st_uid != os.geteuid()
        ):
            raise ValueError("private configuration required")
        return json.load(f)


def sync(config):
    cfg = read(config)
    if cfg.get("paused"):
        return "paused"
    root = Path(cfg["state"])
    root.mkdir(mode=0o700, exist_ok=True)
    if (
        root.is_symlink()
        or root.stat().st_mode & 0o077
        or root.stat().st_uid != os.geteuid()
    ):
        raise ValueError("private cursor directory required")
    url = cfg["endpoint"].rstrip("/") + "/release"
    parsed = urlsplit(url)
    if (
        parsed.username
        or parsed.query
        or parsed.fragment
        or not parsed.hostname
        or not (
            parsed.scheme == "https"
            or parsed.scheme == "http"
            and parsed.hostname in ("127.0.0.1", "::1")
        )
    ):
        raise ValueError("require protected endpoint")
    with (root / "sync.lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        cursor = root / "cursor"
        source = cfg["source"]
        scope = [
            source,
            cfg["project"],
            str(Path(cfg["data"]).resolve()),
            cfg["policy"],
        ]
        since = (
            read(cursor)
            if cursor.exists()
            else {"scope": scope, "after": 0, "previous": None}
        )
        if since["scope"] != scope:
            raise ValueError("feed binding changed")

        def pull():
            if read(config) != cfg:
                raise ValueError("authorization changed")
            request = Request(
                url,
                data=json.dumps(
                    {
                        "op": "evidence",
                        "source": source,
                        "after": since["after"],
                        "previous": since["previous"],
                    }
                ).encode(),
                headers={
                    "Content-Type": "application/json",
                    "Authorization": "Bearer " + cfg["token"],
                },
            )
            with build_opener(NoRedirect).open(request, timeout=15) as res:
                raw = res.read(4 * 1024 * 1024 + 1)
                if len(raw) > 4 * 1024 * 1024:
                    raise ValueError("oversized evidence page")
                return json.loads(raw)

        page = pull()
        if (
            page["source"] != source
            or page["after"] != since["after"]
            or page["previous"] != since["previous"]
            or page["next_cursor"] != since["after"] + len(page["items"])
        ):
            raise ValueError("evidence discontinuity")
        if not page["items"]:
            return "idle"
        with tempfile.TemporaryDirectory(dir=root) as tmp:
            data = Path(tmp) / "page"
            data.write_text(json.dumps(page))
            if read(config) != cfg:
                raise ValueError("authorization changed")
            result = subprocess.run(
                [
                    cfg["host"],
                    "--role",
                    "import-rsi",
                    "--data",
                    cfg["data"],
                    "--project-id",
                    cfg["project"],
                    "--source",
                    source,
                    "--evidence",
                    str(data),
                    "--page-digest",
                    page["page_digest"],
                ],
                capture_output=True,
                check=True,
                timeout=60,
            )
            receipt = json.loads(result.stdout)
            if (
                receipt["cursor"] != page["next_cursor"]
                or receipt["chain"] != page["items"][-1]["chain"]
            ):
                raise ValueError("receipt mismatch")
            position = Path(tmp) / "next"
            with position.open("w") as f:
                os.fchmod(f.fileno(), 0o600)
                json.dump(
                    {
                        "scope": scope,
                        "after": receipt["cursor"],
                        "previous": receipt["chain"],
                    },
                    f,
                )
                f.flush()
                os.fsync(f.fileno())
            os.replace(position, cursor)
            directory = os.open(root, os.O_RDONLY)
            try:
                os.fsync(directory)
            finally:
                os.close(directory)
        return "imported"


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("config", type=Path)
    parser.add_argument("--poll-seconds", type=int, default=0)
    args = parser.parse_args()
    while True:
        print(sync(args.config), flush=True)
        if not args.poll_seconds:
            break
        time.sleep(max(5, args.poll_seconds))
