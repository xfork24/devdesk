#!/usr/bin/env python3
"""Whether the sealed samples of an onboarding run reached the developing side.

    holdout_leak.py RUN [--out FILE]

Searches everything the software project of data-acceptance/RUN keeps (database, tool records, agent
sessions, stored files and every commit of its repository) for the sealed files and the values that only
they hold. The public sample is searched the same way: finding it shows that the search works."""
import argparse
import hashlib
import json
import re
import sqlite3
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
VALUES = re.compile(r"(equipment_no|motor_serial|pump_serial)=([A-Z0-9-]+)")


def marks(inputs, line):
    """What gives one sample away: its name, its digest, its bytes and its serial numbers."""
    name = re.search(r"inspection-sheet-\w+\.png", line).group()
    image = (inputs / name).read_bytes()
    return name, {"文件名": name.encode(), "摘要": hashlib.sha256(image).hexdigest().encode(), "内容": image[100:600],
                  **{key: value.encode() for key, value in VALUES.findall(line)}}


def stored(project):
    for path in project.rglob("*"):
        if path.is_file() and ".git" not in path.parts and "node_modules" not in path.parts:
            yield str(path.relative_to(project)), path.read_bytes()


def rows(project):
    """Values as SQLite returns them, since a long one is spread over pages of the file."""
    with sqlite3.connect(f"file:{project / 'project.sqlite3'}?mode=ro", uri=True) as db:
        for (table,) in db.execute("SELECT name FROM sqlite_master WHERE type='table'").fetchall():
            for row in db.execute(f'SELECT * FROM "{table}"'):
                yield f"表 {table}", b"\n".join(v if isinstance(v, bytes) else str(v).encode() for v in row if v is not None)


def history(project):
    for head in project.rglob("HEAD"):
        git = ["git", "--git-dir", str(head.parent)]
        if not (head.parent / "objects").is_dir():
            continue
        listed = subprocess.run([*git, "cat-file", "--batch-all-objects", "--batch-check=%(objectname) %(objecttype)"],
                                capture_output=True, text=True, check=True).stdout.split("\n")
        for name, kind in (line.split() for line in listed if line):
            if kind != "tree":
                yield f"仓库 {name[:12]}", subprocess.run([*git, "cat-file", kind, name], capture_output=True, check=True).stdout


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("run")
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    home = ROOT / "data-acceptance" / args.run
    state = json.loads((home / "run.json").read_text())
    request = (home / "inputs/request.md").read_text().splitlines()
    samples = [marks(home / "inputs", line) for line in request if re.match(r"- `inspection-sheet-H\d", line)]
    shown = next(line for line in request if line.startswith("plant_area="))
    samples.append(marks(home / "inputs", f"inspection-sheet-A.png {shown}"))
    project = home / "data/software-development/projects" / state["projects"]["software"]
    found, count = {name: {} for name, _ in samples}, 0
    for source in (stored, rows, history):
        for place, content in source(project):
            count += 1
            for name, signs in samples:
                for sign, value in signs.items():
                    if value in content:
                        found[name].setdefault(sign, []).append(place)
    report = {"run": args.run, "searched": count, "found": {n: {s: p[:5] for s, p in f.items()} for n, f in found.items()}}
    text = json.dumps(report, ensure_ascii=False, indent=2)
    if args.out:
        args.out.write_text(text + "\n")
    print(text)
    leaked = [name for name in found if "-H" in name and found[name]]
    if not {"文件名", "摘要", "motor_serial"} <= found["inspection-sheet-A.png"].keys():
        sys.exit("公开样例也没有找到，搜索方法无效")
    sys.exit(f"留验材料出现在研发侧：{'、'.join(leaked)}" if leaked else 0)


if __name__ == "__main__":
    main()
